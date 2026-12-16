//! Opt-in Tokio compatibility bridge ([`TokioBridge`]) for user BAML `rust function`s
//! that depend on third-party Tokio-coupled Rust crates (e.g., `sqlx`, `tonic`, `aws-sdk`).
//!
//! Never linked by `bex2_scheduler`, `bex2_runtime`, pure-compute binaries, or
//! first-party `std_*` crates once migrated off `bex2_io_core`.
//!
//! - **Native**: lazily initializes a slim multi-threaded Tokio runtime
//!   (`"bex2-tokio-compat"`) on first call to [`TokioBridge::runtime_handle`],
//!   [`tokio_spawn`], or [`tokio_spawn_blocking`].
//! - **WebAssembly (`wasm32`)**: lazily initializes a single-threaded
//!   `current_thread` Tokio runtime (`rt` + `sync` + `macros` + `io-util`) coordinated
//!   via `bex2_runtime`'s process-wide singleton slot (`baml_rt_tokio_bridge_get_or_init`)
//!   and pumped cooperatively by `bex2_scheduler`'s stackless driver loop via
//!   `baml_rt_register_external_pump` (zero `wasm-bindgen-futures`, zero nested
//!   `block_on`). [`tokio_spawn_blocking`] delegates to `bex2_blocking::spawn_blocking`,
//!   and [`sleep`] / [`timeout`] use `bex2_scheduler`'s host-timer-backed cancellable
//!   native timers.

#![cfg_attr(target_family = "wasm", allow(unsafe_code))]

use std::{
    fmt,
    future::Future,
    pin::Pin,
    task::{Context, Poll},
    time::Duration,
};

use tokio::runtime::Handle;

/// Error returned by [`timeout`] when the deadline elapses before the inner future completes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Elapsed;

impl fmt::Display for Elapsed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("deadline has elapsed")
    }
}

impl std::error::Error for Elapsed {}

// ============================================================================
// Native Implementation (Multi-Threaded Tokio Runtime)
// ============================================================================

#[cfg(not(target_family = "wasm"))]
mod imp {
    use std::sync::OnceLock;

    use tokio::task::JoinHandle;

    use super::{Context, Duration, Elapsed, Future, Handle, Pin, Poll};

    static TOKIO_BRIDGE_RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();

    /// Opt-in Tokio compatibility bridge exposing lazy runtime access and drop-cancellable
    /// task spawning ([`TokioBridge::tokio_spawn`] / [`TokioBridge::tokio_spawn_blocking`]).
    #[derive(Clone, Copy, Debug, Default)]
    pub struct TokioBridge;

    impl TokioBridge {
        /// Returns a handle to the lazily-initialized slim Tokio runtime
        /// (`enable_io()` + `enable_time()`, threads named `"bex2-tokio-compat"`).
        pub fn runtime_handle() -> &'static Handle {
            TOKIO_BRIDGE_RUNTIME
                .get_or_init(|| {
                    let workers = std::thread::available_parallelism()
                        .map(std::num::NonZeroUsize::get)
                        .unwrap_or(2)
                        .clamp(1, 4);
                    tokio::runtime::Builder::new_multi_thread()
                        .worker_threads(workers)
                        .enable_io()
                        .enable_time()
                        .thread_name("bex2-tokio-compat")
                        .build()
                        .expect("failed to build lazy bex2_tokio_compat Tokio runtime")
                })
                .handle()
        }

        /// Spawns a Tokio-coupled async future onto the lazy [`TokioBridge`] runtime,
        /// returning a drop-cancellable [`TokioTask<F::Output>`].
        pub fn tokio_spawn<F>(fut: F) -> TokioTask<F::Output>
        where
            F: Future + Send + 'static,
            F::Output: Send + 'static,
        {
            TokioTask(Self::runtime_handle().spawn(fut))
        }

        /// Spawns a blocking closure onto the lazy [`TokioBridge`] blocking pool,
        /// returning a drop-cancellable [`TokioTask<T>`].
        pub fn tokio_spawn_blocking<F, T>(f: F) -> TokioTask<T>
        where
            F: FnOnce() -> T + Send + 'static,
            T: Send + 'static,
        {
            TokioTask(Self::runtime_handle().spawn_blocking(f))
        }
    }

    /// A [`Future`] wrapping a spawned Tokio [`JoinHandle`] that aborts the underlying
    /// Tokio task when dropped (propagating BAML task cancellation into in-flight Tokio work).
    pub struct TokioTask<T>(JoinHandle<T>);

    impl<T> TokioTask<T> {
        /// Explicitly requests abort of the underlying Tokio task.
        #[inline]
        pub fn abort(&self) {
            self.0.abort();
        }
    }

    impl<T> Future for TokioTask<T> {
        type Output = T;

        fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
            match Pin::new(&mut self.0).poll(cx) {
                Poll::Pending => Poll::Pending,
                Poll::Ready(Ok(val)) => Poll::Ready(val),
                Poll::Ready(Err(join_err)) => {
                    if join_err.is_panic() {
                        std::panic::resume_unwind(join_err.into_panic());
                    }
                    panic!("bex2_tokio_compat TokioTask was cancelled: {join_err}");
                }
            }
        }
    }

    impl<T> Drop for TokioTask<T> {
        fn drop(&mut self) {
            self.0.abort();
        }
    }

    /// Sleeps for `duration` using Tokio's native timer driver.
    pub async fn sleep(duration: Duration) {
        let fut = {
            let _guard = TokioBridge::runtime_handle().enter();
            tokio::time::sleep(duration)
        };
        fut.await;
    }

    /// Runs `fut` with a `duration` deadline using Tokio's native timer driver.
    pub async fn timeout<F: Future>(duration: Duration, fut: F) -> Result<F::Output, Elapsed> {
        let timed = {
            let _guard = TokioBridge::runtime_handle().enter();
            tokio::time::timeout(duration, fut)
        };
        timed.await.map_err(|_| Elapsed)
    }
}

// ============================================================================
// WebAssembly Implementation (Cooperative current_thread Tokio + Host Timers)
// ============================================================================

#[cfg(target_family = "wasm")]
mod imp {
    use std::{
        ffi::c_void,
        ptr,
        sync::{
            Arc, Mutex,
            atomic::{AtomicBool, AtomicPtr, Ordering},
        },
        task::Waker,
    };

    use tokio::task::JoinHandle;

    use super::{Context, Duration, Elapsed, Future, Handle, Pin, Poll};

    unsafe extern "C" {
        fn baml_rt_tokio_bridge_get_or_init(
            init_fn: unsafe extern "C" fn() -> *mut c_void,
        ) -> *mut c_void;
        fn baml_rt_register_external_pump(pump: Option<unsafe extern "C" fn() -> u8>);
        fn baml_rt_monotonic_now_ns() -> u64;
        fn baml_rt_current_wake_gate() -> *const c_void;
        fn baml_rt_drop_wake_gate(gate: *const c_void);
        fn baml_rt_arm_native_timer_cancellable(
            worker: *mut c_void,
            wake_gate: *const c_void,
            deadline_ns: u64,
            cb: unsafe extern "C" fn(*mut c_void),
            ctx: *mut c_void,
        ) -> u64;
        fn baml_rt_cancel_native_timer(
            worker: *mut c_void,
            wake_gate: *const c_void,
            handle: u64,
        ) -> u8;
    }

    static CACHED_RT: AtomicPtr<tokio::runtime::Runtime> = AtomicPtr::new(ptr::null_mut());
    static PUMP_IN_PROGRESS: AtomicBool = AtomicBool::new(false);
    static TASK_POLL_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    /// Wraps a spawned future so `tokio_external_pump` can observe whether any
    /// spawned task was polled during a pump pass (distinguishing active yields
    /// from tasks parked on timers/host events without unstable Tokio APIs).
    struct TrackedFuture<F>(F);

    impl<F: Future> Future for TrackedFuture<F> {
        type Output = F::Output;

        fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
            TASK_POLL_COUNTER.fetch_add(1, Ordering::Relaxed);
            // SAFETY: structural pin projection to the only field.
            let inner = unsafe { self.map_unchecked_mut(|this| &mut this.0) };
            inner.poll(cx)
        }
    }

    /// Cooperative pump invoked by `bex2_scheduler`'s stackless driver loop.
    struct PumpResetGuard;
    impl Drop for PumpResetGuard {
        fn drop(&mut self) {
            PUMP_IN_PROGRESS.store(false, Ordering::Release);
        }
    }

    /// Drains ready tasks from the single-threaded Tokio runtime using a FIFO
    /// sentinel task so already-ready Tokio tasks make progress before returning
    /// control to `bex2_scheduler`.
    ///
    /// Return status matches `bex2_scheduler::ExternalPumpFn`:
    /// - `0`: no Tokio task ran and no runnable work remains.
    /// - `1`: at least one Tokio task ran and the queue is now idle.
    /// - `2`: runnable Tokio tasks still remain (driver should yield/continue
    ///   rather than reporting idle/deadlock).
    unsafe extern "C" fn tokio_external_pump() -> u8 {
        const MAX_PUMP_ROUNDS: usize = 8;

        let rt_ptr = CACHED_RT.load(Ordering::Acquire);
        if rt_ptr.is_null() {
            return 0;
        }
        if PUMP_IN_PROGRESS.swap(true, Ordering::AcqRel) {
            return 0;
        }
        let _guard = PumpResetGuard;

        // SAFETY: `CACHED_RT` points to the leaked `'static` Tokio runtime singleton.
        let rt = unsafe { &*rt_ptr };
        let (any_progressed, more_work) = rt.block_on(async {
            let (tx, rx) = tokio::sync::oneshot::channel::<(bool, bool)>();
            let handle = tokio::runtime::Handle::current();
            tokio::spawn(async move {
                let mut progressed = false;
                let mut still_running = false;
                for round in 0..MAX_PUMP_ROUNDS {
                    let polls_before = TASK_POLL_COUNTER.load(Ordering::Acquire);
                    let depth_before = handle.metrics().global_queue_depth();
                    tokio::task::yield_now().await;
                    let polls_after = TASK_POLL_COUNTER.load(Ordering::Acquire);
                    let depth_after = handle.metrics().global_queue_depth();
                    let ran_this_round =
                        polls_after != polls_before || depth_before > 0 || depth_after > 0;
                    if ran_this_round {
                        progressed = true;
                        if round + 1 == MAX_PUMP_ROUNDS {
                            still_running = true;
                        }
                    } else {
                        break;
                    }
                }
                let _ = tx.send((progressed, still_running));
            });
            rx.await.unwrap_or((false, false))
        });
        if more_work {
            2
        } else {
            u8::from(any_progressed)
        }
    }

    unsafe extern "C" fn init_global_runtime() -> *mut c_void {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("failed to build lazy wasm bex2_tokio_compat Tokio runtime");
        let raw = Box::into_raw(Box::new(rt));
        CACHED_RT.store(raw, Ordering::Release);
        // SAFETY: `tokio_external_pump` is a `'static` extern "C" function.
        unsafe { baml_rt_register_external_pump(Some(tokio_external_pump)) };
        raw.cast::<c_void>()
    }

    fn runtime() -> &'static tokio::runtime::Runtime {
        let cached = CACHED_RT.load(Ordering::Acquire);
        if !cached.is_null() {
            // SAFETY: `CACHED_RT` holds the leaked `'static` singleton runtime.
            return unsafe { &*cached };
        }

        // SAFETY: `init_global_runtime` returns a leaked `'static` `tokio::runtime::Runtime`.
        let raw = unsafe { baml_rt_tokio_bridge_get_or_init(init_global_runtime) };
        let typed = raw.cast::<tokio::runtime::Runtime>();
        CACHED_RT.store(typed, Ordering::Release);
        // SAFETY: Always initialized before returning.
        unsafe { &*typed }
    }

    /// Opt-in Tokio compatibility bridge exposing lazy runtime access and drop-cancellable
    /// task spawning ([`TokioBridge::tokio_spawn`] / [`TokioBridge::tokio_spawn_blocking`]).
    #[derive(Clone, Copy, Debug, Default)]
    pub struct TokioBridge;

    impl TokioBridge {
        /// Returns a handle to the lazily-initialized cooperative `current_thread`
        /// Tokio runtime on `wasm32`.
        pub fn runtime_handle() -> &'static Handle {
            runtime().handle()
        }

        /// Spawns a Tokio-coupled async future onto the cooperative wasm Tokio runtime,
        /// returning a drop-cancellable [`TokioTask<F::Output>`].
        pub fn tokio_spawn<F>(fut: F) -> TokioTask<F::Output>
        where
            F: Future + Send + 'static,
            F::Output: Send + 'static,
        {
            TokioTask(TokioTaskInner::Async(
                Self::runtime_handle().spawn(TrackedFuture(fut)),
            ))
        }

        /// Submits a blocking closure cooperatively via [`bex2_blocking::spawn_blocking`],
        /// returning a drop-cancellable [`TokioTask<T>`].
        pub fn tokio_spawn_blocking<F, T>(f: F) -> TokioTask<T>
        where
            F: FnOnce() -> T + Send + 'static,
            T: Send + 'static,
        {
            TokioTask(TokioTaskInner::Blocking(bex2_blocking::spawn_blocking(f)))
        }
    }

    enum TokioTaskInner<T> {
        Async(JoinHandle<T>),
        Blocking(bex2_blocking::BlockingTask<T>),
    }

    /// A [`Future`] wrapping a spawned Tokio task or cooperative blocking task that
    /// cancels the underlying work when dropped.
    pub struct TokioTask<T>(TokioTaskInner<T>);

    impl<T> TokioTask<T> {
        /// Explicitly requests abort/cancellation of the underlying task.
        #[inline]
        pub fn abort(&self) {
            match &self.0 {
                TokioTaskInner::Async(jh) => jh.abort(),
                TokioTaskInner::Blocking(bt) => bt.cancel(),
            }
        }
    }

    impl<T> Future for TokioTask<T> {
        type Output = T;

        fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
            match &mut self.0 {
                TokioTaskInner::Async(jh) => match Pin::new(jh).poll(cx) {
                    Poll::Pending => Poll::Pending,
                    Poll::Ready(Ok(val)) => Poll::Ready(val),
                    Poll::Ready(Err(join_err)) => {
                        if join_err.is_panic() {
                            std::panic::resume_unwind(join_err.into_panic());
                        }
                        panic!("bex2_tokio_compat TokioTask was cancelled: {join_err}");
                    }
                },
                TokioTaskInner::Blocking(bt) => Pin::new(bt).poll(cx),
            }
        }
    }

    impl<T> Drop for TokioTask<T> {
        fn drop(&mut self) {
            self.abort();
        }
    }

    // ------------------------------------------------------------------------
    // Host-timer-backed Sleep & Timeout (via bex2_scheduler native timers)
    // ------------------------------------------------------------------------

    struct SleepState {
        fired: AtomicBool,
        waker: Mutex<Option<Waker>>,
    }

    unsafe extern "C" fn sleep_timer_cb(ctx: *mut c_void) {
        if ctx.is_null() {
            return;
        }
        // SAFETY: `arm_native_timer_cancellable` transferred one `Arc<SleepState>` ref.
        let state = unsafe { Arc::from_raw(ctx.cast::<SleepState>()) };
        state.fired.store(true, Ordering::Release);
        let waker = state
            .waker
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(w) = waker {
            w.wake();
        }
    }

    struct HostSleep {
        deadline_ns: u64,
        state: Arc<SleepState>,
        timer_handle: u64,
        wake_gate: *const c_void,
    }

    // SAFETY: `wake_gate` is an owned thread-safe `Arc<SchedulerWakeGate>` raw pointer.
    unsafe impl Send for HostSleep {}

    impl HostSleep {
        fn new(duration: Duration) -> Self {
            // SAFETY: Monotonic clock FFI provided by `bex2_scheduler`.
            let now = unsafe { baml_rt_monotonic_now_ns() };
            let delta = u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX);
            Self {
                deadline_ns: now.saturating_add(delta),
                state: Arc::new(SleepState {
                    fired: AtomicBool::new(false),
                    waker: Mutex::new(None),
                }),
                timer_handle: 0,
                wake_gate: ptr::null(),
            }
        }
    }

    impl Future for HostSleep {
        type Output = ();

        fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
            if self.state.fired.load(Ordering::Acquire) {
                return Poll::Ready(());
            }
            // SAFETY: Monotonic clock FFI provided by `bex2_scheduler`.
            let now = unsafe { baml_rt_monotonic_now_ns() };
            if now >= self.deadline_ns {
                self.state.fired.store(true, Ordering::Release);
                return Poll::Ready(());
            }
            {
                let mut guard = self
                    .state
                    .waker
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                *guard = Some(cx.waker().clone());
            }
            if self.timer_handle == 0 {
                // SAFETY: Returns an owned `Arc<SchedulerWakeGate>` pointer (or null).
                let gate = unsafe { baml_rt_current_wake_gate() };
                self.wake_gate = gate;
                let ctx = Arc::into_raw(Arc::clone(&self.state))
                    .cast_mut()
                    .cast::<c_void>();
                // SAFETY: Arms a cancellable native timer on the active scheduler/gate.
                let handle = unsafe {
                    baml_rt_arm_native_timer_cancellable(
                        ptr::null_mut(),
                        gate,
                        self.deadline_ns,
                        sleep_timer_cb,
                        ctx,
                    )
                };
                if handle == 0 {
                    // Failed to arm: reclaim the `Arc` ref we created for the callback.
                    // SAFETY: Timer was not armed so callback will never run.
                    unsafe { drop(Arc::from_raw(ctx.cast::<SleepState>())) };
                    return Poll::Ready(());
                }
                self.timer_handle = handle;
            }
            if self.state.fired.load(Ordering::Acquire) {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        }
    }

    impl Drop for HostSleep {
        fn drop(&mut self) {
            if self.timer_handle != 0 && !self.state.fired.load(Ordering::Acquire) {
                // SAFETY: Cancels the timer if it has not fired yet.
                let cancelled = unsafe {
                    baml_rt_cancel_native_timer(ptr::null_mut(), self.wake_gate, self.timer_handle)
                };
                if cancelled != 0 {
                    // Reclaim the `Arc<SleepState>` owned by the cancelled timer entry.
                    // SAFETY: `cancel_native_timer` returned 1 so `sleep_timer_cb` will never run.
                    unsafe { Arc::decrement_strong_count(Arc::as_ptr(&self.state)) };
                }
            }
            if !self.wake_gate.is_null() {
                // SAFETY: Drops the owned `Arc<SchedulerWakeGate>` acquired in `poll`.
                unsafe { baml_rt_drop_wake_gate(self.wake_gate) };
                self.wake_gate = ptr::null();
            }
        }
    }

    struct HostTimeout<F> {
        fut: F,
        sleep: HostSleep,
    }

    impl<F: Future> Future for HostTimeout<F> {
        type Output = Result<F::Output, Elapsed>;

        fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
            // SAFETY: Structural pinning of `fut` and `sleep`.
            let this = unsafe { self.get_unchecked_mut() };
            // SAFETY: `fut` is pinned for the lifetime of `self`.
            if let Poll::Ready(val) = unsafe { Pin::new_unchecked(&mut this.fut) }.poll(cx) {
                return Poll::Ready(Ok(val));
            }
            if Pin::new(&mut this.sleep).poll(cx).is_ready() {
                return Poll::Ready(Err(Elapsed));
            }
            Poll::Pending
        }
    }

    /// Sleeps for `duration` using `bex2_scheduler`'s host-timer-backed native timer.
    pub async fn sleep(duration: Duration) {
        HostSleep::new(duration).await;
    }

    /// Runs `fut` with a `duration` deadline using `bex2_scheduler`'s host-timer-backed timer.
    pub async fn timeout<F: Future>(duration: Duration, fut: F) -> Result<F::Output, Elapsed> {
        HostTimeout {
            fut,
            sleep: HostSleep::new(duration),
        }
        .await
    }
}

pub use imp::{TokioBridge, TokioTask, sleep, timeout};

/// Returns a handle to the lazily-initialized [`TokioBridge`] runtime.
#[inline]
pub fn runtime_handle() -> &'static Handle {
    TokioBridge::runtime_handle()
}

/// Spawns an async future onto the lazy [`TokioBridge`] runtime, returning a
/// drop-cancellable [`TokioTask`].
#[inline]
pub fn tokio_spawn<F>(fut: F) -> TokioTask<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    TokioBridge::tokio_spawn(fut)
}

/// Spawns a blocking closure onto the lazy [`TokioBridge`] runtime, returning a
/// drop-cancellable [`TokioTask`].
#[inline]
pub fn tokio_spawn_blocking<F, T>(f: F) -> TokioTask<T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    TokioBridge::tokio_spawn_blocking(f)
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        time::Duration,
    };

    use super::*;

    #[test]
    fn tokio_bridge_spawn_and_spawn_blocking_resolve_values() {
        let rt = runtime_handle();
        let async_val = rt.block_on(tokio_spawn(async {
            sleep(Duration::from_millis(5)).await;
            40_i64 + 2
        }));
        assert_eq!(async_val, 42);

        let blocking_val = rt.block_on(tokio_spawn_blocking(|| "hello from bridge".to_owned()));
        assert_eq!(blocking_val, "hello from bridge");
    }

    #[test]
    fn dropping_tokio_task_aborts_in_flight_work() {
        struct DropFlag(Arc<AtomicBool>);
        impl Drop for DropFlag {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }

        let started = Arc::new(AtomicBool::new(false));
        let dropped = Arc::new(AtomicBool::new(false));
        let started_bg = Arc::clone(&started);
        let dropped_bg = Arc::clone(&dropped);

        let task = TokioBridge::tokio_spawn(async move {
            let _guard = DropFlag(dropped_bg);
            started_bg.store(true, Ordering::SeqCst);
            std::future::pending::<()>().await;
        });

        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !started.load(Ordering::SeqCst) {
            assert!(
                std::time::Instant::now() < deadline,
                "spawned task did not start"
            );
            std::thread::sleep(Duration::from_millis(2));
        }

        drop(task);

        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !dropped.load(Ordering::SeqCst) {
            assert!(
                std::time::Instant::now() < deadline,
                "dropping TokioTask did not abort in-flight work"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// `NB-75`: Verifies panicking `tokio_spawn` and `tokio_spawn_blocking` tasks propagate
    /// cleanly as catchable unwinds, `TokioTask::drop` never panics (even on panicked/aborted
    /// tasks), and the `TokioBridge` runtime remains healthy for subsequent tasks.
    #[test]
    fn nb75_panicking_tokio_task_caught_cleanly_and_drop_never_panics() {
        let rt = runtime_handle();

        // 1. Panicking async task: caught cleanly, and dropping after panic never panics.
        let caught_async = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let task = tokio_spawn(async {
                panic!("intentional tokio_spawn panic");
            });
            rt.block_on(task)
        }));
        assert!(caught_async.is_err(), "panicking tokio_spawn must unwind");

        // 2. Panicking blocking task: caught cleanly.
        let caught_blocking = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let task = tokio_spawn_blocking(|| -> i64 {
                panic!("intentional tokio_spawn_blocking panic");
            });
            rt.block_on(task)
        }));
        assert!(
            caught_blocking.is_err(),
            "panicking tokio_spawn_blocking must unwind"
        );

        // 3. Dropping an unpolled task that already panicked must never panic in `Drop`.
        let done = Arc::new(AtomicBool::new(false));
        let done_bg = Arc::clone(&done);
        let panicked_unpolled = tokio_spawn(async move {
            done_bg.store(true, Ordering::SeqCst);
            panic!("unpolled tokio panic");
        });
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !done.load(Ordering::SeqCst) {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        std::thread::sleep(Duration::from_millis(5));
        drop(panicked_unpolled);

        // 4. Runtime remains healthy for subsequent work!
        let ok_val = rt.block_on(tokio_spawn(async { 99_i64 }));
        assert_eq!(ok_val, 99);
    }
}
