//! Runtime-agnostic `hyper` 1.x [`BexHyperExecutor`] (spawning stackless
//! `NativeFutureTask`s directly onto `bex2_scheduler`), [`BexHyperTimer`] /
//! [`BexSleep`] (backed by `baml_rt_arm_native_timer`), and zero-Tokio
//! [`sleep`] / [`timeout`] helpers.

use std::{
    ffi::c_void,
    fmt,
    future::Future,
    pin::Pin,
    ptr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll, Waker},
    time::{Duration, Instant},
};

unsafe extern "C" {
    fn bex2_scheduler_spawn_native_future(
        worker: *mut c_void,
        data: *mut c_void,
        poll_fn: unsafe extern "C" fn(*mut c_void, *mut c_void) -> u8,
        drop_fn: unsafe extern "C" fn(*mut c_void),
    ) -> *mut c_void;
    fn bex2_scheduler_cancel_native_future(handle: *mut c_void);
    fn bex2_scheduler_drop_native_future_handle(handle: *mut c_void);
    fn baml_rt_arm_native_timer(
        worker: *mut c_void,
        deadline_ns: u64,
        cb: unsafe extern "C" fn(*mut c_void),
        ctx: *mut c_void,
    ) -> u8;
    fn baml_rt_monotonic_now_ns() -> u64;
}

// ============================================================================
// BexHyperExecutor (hyper::rt::Executor -> NativeFutureTask on BexScheduler)
// ============================================================================

/// Cancellation handle for a stackless `NativeFutureTask` spawned on `bex2_scheduler`.
///
/// Dropping this handle detaches the task cleanly; call [`Self::cancel`] to request
/// prompt drop on an `OSWorker`.
pub struct NativeTaskHandle {
    raw: *mut c_void,
}

// SAFETY: Opaque refcounted `NativeFutureHandle` pointer is `Send + Sync`.
unsafe impl Send for NativeTaskHandle {}
// SAFETY: Operations on `NativeFutureHandle` are atomic.
unsafe impl Sync for NativeTaskHandle {}

impl NativeTaskHandle {
    /// Requests cancellation of the spawned `NativeFutureTask`.
    pub fn cancel(&self) {
        if !self.raw.is_null() {
            // SAFETY: Valid opaque `NativeFutureHandle` returned by `bex2_scheduler_spawn_native_future`.
            unsafe { bex2_scheduler_cancel_native_future(self.raw) };
        }
    }
}

impl Drop for NativeTaskHandle {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            let h = std::mem::replace(&mut self.raw, ptr::null_mut());
            // SAFETY: Transfers ownership of opaque `NativeFutureHandle`.
            unsafe { bex2_scheduler_drop_native_future_handle(h) };
        }
    }
}

struct BoxedNativeFuture<F> {
    fut: Pin<Box<F>>,
}

unsafe extern "C" fn poll_boxed_native_future<F: Future<Output = ()> + Send + 'static>(
    data: *mut c_void,
    cx_ptr: *mut c_void,
) -> u8 {
    // SAFETY: Exclusively polled while `NF_RUNNING` is held by `NativeFutureTask`.
    let state = unsafe { &mut *data.cast::<BoxedNativeFuture<F>>() };
    // SAFETY: `bex2_scheduler` passes a valid `&mut Context<'_>`.
    let cx = unsafe { &mut *cx_ptr.cast::<Context<'_>>() };
    match state.fut.as_mut().poll(cx) {
        Poll::Ready(()) => 0,
        Poll::Pending => 1,
    }
}

unsafe extern "C" fn drop_boxed_native_future<F: Future<Output = ()> + Send + 'static>(
    data: *mut c_void,
) {
    if !data.is_null() {
        // SAFETY: Allocated via `Box::into_raw` in `spawn_native`.
        unsafe { drop(Box::from_raw(data.cast::<BoxedNativeFuture<F>>())) };
    }
}

/// Spawns a stackless Rust `Future<Output = ()> + Send + 'static` directly as a
/// `NativeFutureTask` on the active `OSWorker`'s `BexScheduler` (zero `BexTaskStack`,
/// zero Tokio!).
pub fn spawn_native<F>(fut: F) -> NativeTaskHandle
where
    F: Future<Output = ()> + Send + 'static,
{
    let state = Box::new(BoxedNativeFuture { fut: Box::pin(fut) });
    let data = Box::into_raw(state).cast::<c_void>();
    // Passing null `worker` resolves the current `OSWorker`'s `BexScheduler` via TLS.
    // SAFETY: `data` is `Send + 'static` and `poll`/`drop` match `BoxedNativeFuture<F>`.
    let raw = unsafe {
        bex2_scheduler_spawn_native_future(
            ptr::null_mut(),
            data,
            poll_boxed_native_future::<F>,
            drop_boxed_native_future::<F>,
        )
    };
    NativeTaskHandle { raw }
}

/// `hyper::rt::Executor` implementation spawning stackless `NativeFutureTask`s
/// directly onto `bex2_scheduler`.
#[cfg(feature = "hyper")]
#[derive(Clone, Copy, Debug, Default)]
pub struct BexHyperExecutor;

#[cfg(feature = "hyper")]
impl BexHyperExecutor {
    /// Creates a new [`BexHyperExecutor`].
    #[inline]
    pub const fn new() -> Self {
        Self
    }
}

#[cfg(feature = "hyper")]
impl<F> hyper::rt::Executor<F> for BexHyperExecutor
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    fn execute(&self, fut: F) {
        let handle = spawn_native(async move {
            let _ = fut.await;
        });
        // Dropping `handle` detaches the `NativeFutureTask` so it runs to completion.
        drop(handle);
    }
}

// ============================================================================
// BexHyperTimer & BexSleep (hyper::rt::Timer + Sleep via baml_rt_arm_native_timer)
// ============================================================================

struct SleepState {
    deadline_ns: u64,
    armed: AtomicBool,
    fired: AtomicBool,
    waker: Mutex<Option<Waker>>,
}

unsafe extern "C" fn sleep_timer_callback(ctx: *mut c_void) {
    if ctx.is_null() {
        return;
    }
    // SAFETY: Ownership of the cloned `Arc<SleepState>` was transferred when arming the timer.
    let state = unsafe { Arc::from_raw(ctx.cast::<SleepState>()) };
    state.fired.store(true, Ordering::Release);
    let waker = state.waker.lock().unwrap().take();
    if let Some(w) = waker {
        w.wake();
    }
}

/// Zero-Tokio sleep future backed directly by `bex2_scheduler`'s per-`OSWorker`
/// 4-ary timer heap (`baml_rt_arm_native_timer`).
///
/// Implements [`hyper::rt::Sleep`] (`Send + Sync + Future<Output = ()>`).
pub struct BexSleep {
    state: Arc<SleepState>,
}

impl BexSleep {
    /// Creates a [`BexSleep`] completing after `duration`.
    pub fn for_duration(duration: Duration) -> Self {
        // SAFETY: Read-only monotonic nanosecond clock exported by `bex2_runtime`.
        let now = unsafe { baml_rt_monotonic_now_ns() };
        let dur_ns = u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX);
        let deadline_ns = now.saturating_add(dur_ns);
        Self {
            state: Arc::new(SleepState {
                deadline_ns,
                armed: AtomicBool::new(false),
                fired: AtomicBool::new(dur_ns == 0),
                waker: Mutex::new(None),
            }),
        }
    }

    /// Creates a [`BexSleep`] completing at `deadline`.
    pub fn until(deadline: Instant) -> Self {
        let dur = deadline.saturating_duration_since(Instant::now());
        Self::for_duration(dur)
    }

    /// Returns the monotonic nanosecond deadline of this timer.
    #[inline]
    pub fn deadline_ns(&self) -> u64 {
        self.state.deadline_ns
    }

    fn ensure_armed(&self) {
        if self.state.armed.swap(true, Ordering::AcqRel) {
            return;
        }
        let cloned = Arc::clone(&self.state);
        let raw = Arc::into_raw(cloned).cast_mut().cast::<c_void>();
        // SAFETY: Passing null `worker` arms on the current `OSWorker`'s `BexScheduler`.
        let armed = unsafe {
            baml_rt_arm_native_timer(
                ptr::null_mut(),
                self.state.deadline_ns,
                sleep_timer_callback,
                raw,
            )
        };
        if armed == 0 {
            // Outside an active `BexScheduler` (e.g., standalone unit test): fall back
            // cleanly to `BlockingPool` sleep without touching Tokio.
            // SAFETY: `baml_rt_arm_native_timer` did not take ownership when returning 0.
            let fallback_state = unsafe { Arc::from_raw(raw.cast::<SleepState>()) };
            bex2_blocking::BlockingPool::global().spawn_detached(move || {
                // SAFETY: Monotonic clock.
                let now = unsafe { baml_rt_monotonic_now_ns() };
                let rem = fallback_state.deadline_ns.saturating_sub(now);
                if rem > 0 {
                    std::thread::sleep(Duration::from_nanos(rem));
                }
                fallback_state.fired.store(true, Ordering::Release);
                let waker = fallback_state.waker.lock().unwrap().take();
                if let Some(w) = waker {
                    w.wake();
                }
            });
        }
    }
}

impl Future for BexSleep {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        if self.state.fired.load(Ordering::Acquire) {
            return Poll::Ready(());
        }
        // SAFETY: Monotonic clock.
        let now = unsafe { baml_rt_monotonic_now_ns() };
        if now >= self.state.deadline_ns {
            self.state.fired.store(true, Ordering::Release);
            return Poll::Ready(());
        }

        {
            let mut guard = self.state.waker.lock().unwrap();
            if self.state.fired.load(Ordering::Acquire) {
                return Poll::Ready(());
            }
            *guard = Some(cx.waker().clone());
        }

        self.ensure_armed();

        if self.state.fired.load(Ordering::Acquire) {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}

#[cfg(feature = "hyper")]
impl hyper::rt::Sleep for BexSleep {}

impl Drop for BexSleep {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.state.waker.lock() {
            *guard = None;
        }
    }
}

/// `hyper::rt::Timer` implementation backed by `bex2_scheduler`'s native 4-ary timer heaps.
#[cfg(feature = "hyper")]
#[derive(Clone, Copy, Debug, Default)]
pub struct BexHyperTimer;

#[cfg(feature = "hyper")]
impl BexHyperTimer {
    /// Creates a new [`BexHyperTimer`].
    #[inline]
    pub const fn new() -> Self {
        Self
    }
}

#[cfg(feature = "hyper")]
impl hyper::rt::Timer for BexHyperTimer {
    fn sleep(&self, duration: Duration) -> Pin<Box<dyn hyper::rt::Sleep>> {
        Box::pin(BexSleep::for_duration(duration))
    }

    fn sleep_until(&self, deadline: Instant) -> Pin<Box<dyn hyper::rt::Sleep>> {
        Box::pin(BexSleep::until(deadline))
    }
}

/// Zero-Tokio async sleep backed by [`BexHyperTimer`] / `baml_rt_arm_native_timer`.
#[inline]
pub fn sleep(duration: Duration) -> BexSleep {
    BexSleep::for_duration(duration)
}

/// Zero-Tokio async sleep until an [`Instant`] deadline.
#[inline]
pub fn sleep_until(deadline: Instant) -> BexSleep {
    BexSleep::until(deadline)
}

/// Error returned by [`timeout`] when the deadline expires before the inner future resolves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Elapsed;

impl fmt::Display for Elapsed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("deadline has elapsed")
    }
}

impl std::error::Error for Elapsed {}

/// Races `fut` against a zero-Tokio [`BexSleep`] timer of `duration`.
pub fn timeout<F: Future>(duration: Duration, fut: F) -> Timeout<F> {
    Timeout {
        fut: Box::pin(fut),
        sleep: BexSleep::for_duration(duration),
    }
}

/// Future returned by [`timeout`].
pub struct Timeout<F: Future> {
    fut: Pin<Box<F>>,
    sleep: BexSleep,
}

impl<F: Future> Future for Timeout<F> {
    type Output = Result<F::Output, Elapsed>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        if let Poll::Ready(val) = self.fut.as_mut().poll(cx) {
            return Poll::Ready(Ok(val));
        }
        if Pin::new(&mut self.sleep).poll(cx).is_ready() {
            return Poll::Ready(Err(Elapsed));
        }
        Poll::Pending
    }
}
