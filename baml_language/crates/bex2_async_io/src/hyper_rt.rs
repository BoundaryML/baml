//! Runtime-agnostic `hyper` 1.x [`BexHyperExecutor`] (spawning stackless
//! `NativeFutureTask`s directly onto `bex2_scheduler`), [`BexHyperTimer`] /
//! [`BexSleep`] (backed by `baml_rt_arm_native_timer`), and zero-Tokio
//! [`sleep`] / [`timeout`] helpers.

use std::{
    collections::BTreeMap,
    ffi::c_void,
    fmt,
    future::Future,
    mem::ManuallyDrop,
    pin::Pin,
    ptr,
    sync::{
        Arc, Condvar, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    task::{Context, Poll, RawWaker, RawWakerVTable, Waker},
    time::{Duration, Instant},
};

unsafe extern "C" {
    fn baml_rt_spawn_native_future(
        worker: *mut c_void,
        data: *mut c_void,
        poll_fn: unsafe extern "C" fn(*mut c_void, *const c_void) -> u8,
        drop_fn: unsafe extern "C" fn(*mut c_void),
    ) -> *mut c_void;
    #[cfg(feature = "hyper")]
    fn baml_rt_spawn_native_future_on_gate(
        gate: *const c_void,
        data: *mut c_void,
        poll_fn: unsafe extern "C" fn(*mut c_void, *const c_void) -> u8,
        drop_fn: unsafe extern "C" fn(*mut c_void),
    ) -> *mut c_void;
    fn baml_rt_cancel_native_future(handle: *mut c_void);
    fn baml_rt_drop_native_future_handle(handle: *mut c_void);
    fn baml_rt_nf_waker_clone(data: *const c_void) -> *const c_void;
    fn baml_rt_nf_waker_wake(data: *const c_void);
    fn baml_rt_nf_waker_wake_by_ref(data: *const c_void);
    fn baml_rt_nf_waker_drop(data: *const c_void);
    fn baml_rt_current_wake_gate() -> *const c_void;
    fn baml_rt_clone_wake_gate(gate: *const c_void) -> *const c_void;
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
    fn baml_rt_monotonic_now_ns() -> u64;
}

// ============================================================================
// OpaqueWakeGate (Lifetime-Safe Handle to Owning BexScheduler)
// ============================================================================

/// Owned opaque handle (`Arc<SchedulerWakeGate>`) allowing off-worker native spawns
/// and cancellable timers to route cleanly to their owning [`BexScheduler`].
struct OpaqueWakeGate(*const c_void);

// SAFETY: `Arc<SchedulerWakeGate>` is `Send + Sync`.
unsafe impl Send for OpaqueWakeGate {}
// SAFETY: `Arc<SchedulerWakeGate>` is `Send + Sync`.
unsafe impl Sync for OpaqueWakeGate {}

impl OpaqueWakeGate {
    #[inline]
    fn capture_current() -> Option<Self> {
        // SAFETY: Read-only TLS query returning owned `Arc::into_raw` or null.
        let raw = unsafe { baml_rt_current_wake_gate() };
        (!raw.is_null()).then_some(Self(raw))
    }

    #[inline]
    fn as_ptr(&self) -> *const c_void {
        self.0
    }
}

impl Clone for OpaqueWakeGate {
    fn clone(&self) -> Self {
        // SAFETY: Valid owned `Arc<SchedulerWakeGate>` raw pointer.
        let cloned = unsafe { baml_rt_clone_wake_gate(self.0) };
        Self(cloned)
    }
}

impl Drop for OpaqueWakeGate {
    fn drop(&mut self) {
        if !self.0.is_null() {
            let p = std::mem::replace(&mut self.0, ptr::null());
            // SAFETY: Transfers our owned `Arc<SchedulerWakeGate>` reference.
            unsafe { baml_rt_drop_wake_gate(p) };
        }
    }
}

impl fmt::Debug for OpaqueWakeGate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("OpaqueWakeGate").field(&self.0).finish()
    }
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
            // SAFETY: Valid opaque `NativeFutureHandle` returned by `baml_rt_spawn_native_future`.
            unsafe { baml_rt_cancel_native_future(self.raw) };
        }
    }
}

impl Drop for NativeTaskHandle {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            let h = std::mem::replace(&mut self.raw, ptr::null_mut());
            // SAFETY: Transfers ownership of opaque `NativeFutureHandle`.
            unsafe { baml_rt_drop_native_future_handle(h) };
        }
    }
}

static NF_WAKER_VTABLE: RawWakerVTable = RawWakerVTable::new(
    nf_waker_clone,
    nf_waker_wake,
    nf_waker_wake_by_ref,
    nf_waker_drop,
);

unsafe fn nf_waker_clone(data: *const ()) -> RawWaker {
    // SAFETY: Delegates to `bex2_scheduler`'s C-ABI waker clone (`NB-76`).
    let cloned = unsafe { baml_rt_nf_waker_clone(data.cast::<c_void>()) };
    RawWaker::new(cloned.cast::<()>(), &NF_WAKER_VTABLE)
}

unsafe fn nf_waker_wake(data: *const ()) {
    // SAFETY: Consumes one owned `NativeFutureTask` ref via C-ABI (`NB-76`).
    unsafe { baml_rt_nf_waker_wake(data.cast::<c_void>()) };
}

unsafe fn nf_waker_wake_by_ref(data: *const ()) {
    // SAFETY: Borrows live `NativeFutureTask` ref via C-ABI (`NB-76`).
    unsafe { baml_rt_nf_waker_wake_by_ref(data.cast::<c_void>()) };
}

unsafe fn nf_waker_drop(data: *const ()) {
    // SAFETY: Consumes one owned `NativeFutureTask` ref via C-ABI (`NB-76`).
    unsafe { baml_rt_nf_waker_drop(data.cast::<c_void>()) };
}

struct BoxedNativeFuture<F> {
    fut: Pin<Box<F>>,
}

unsafe extern "C" fn poll_boxed_native_future<F: Future<Output = ()> + Send + 'static>(
    data: *mut c_void,
    waker_data: *const c_void,
) -> u8 {
    // SAFETY: Exclusively polled while `NF_RUNNING` is held by `NativeFutureTask`.
    let state = unsafe { &mut *data.cast::<BoxedNativeFuture<F>>() };
    // Construct a local `ManuallyDrop<Waker>` over `bex2_scheduler`'s C-ABI waker ops (`NB-76`):
    // borrowed for this poll (0 atomic refcount delta unless the future clones the waker).
    // SAFETY: `waker_data` stays live for the entire poll via `NativeFutureTask`'s running ref.
    let borrowed_waker = ManuallyDrop::new(unsafe {
        Waker::from_raw(RawWaker::new(waker_data.cast::<()>(), &NF_WAKER_VTABLE))
    });
    let mut cx = Context::from_waker(&borrowed_waker);
    // Guard against unwinding across `extern "C"` (`NB-66`/`NB-75`): on panic return Ready (0)
    // so `NativeFutureTask` drops the future cleanly and transitions to `NF_COMPLETED`.
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        state.fut.as_mut().poll(&mut cx)
    })) {
        Ok(Poll::Pending) => 1,
        Ok(Poll::Ready(())) | Err(_) => 0,
    }
}

unsafe extern "C" fn drop_boxed_native_future<F: Future<Output = ()> + Send + 'static>(
    data: *mut c_void,
) {
    if !data.is_null() {
        // Guard against unwinding across `extern "C"` (`NB-66`/`NB-75`).
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            // SAFETY: Allocated via `Box::into_raw` in `spawn_native`.
            unsafe { drop(Box::from_raw(data.cast::<BoxedNativeFuture<F>>())) };
        }));
    }
}

/// Spawns a stackless Rust `Future<Output = ()> + Send + 'static` directly as a
/// `NativeFutureTask` on the active `OSWorker`'s `BexScheduler` (zero `BexTaskStack`,
/// zero Tokio!).
///
/// # Panics
/// Panics if invoked off-worker with no active `BexScheduler` (`NB-65`: never silently
/// drops a spawned future).
pub fn spawn_native<F>(fut: F) -> NativeTaskHandle
where
    F: Future<Output = ()> + Send + 'static,
{
    let state = Box::new(BoxedNativeFuture { fut: Box::pin(fut) });
    let data = Box::into_raw(state).cast::<c_void>();
    // Passing null `worker` resolves the current `OSWorker`'s `BexScheduler` via TLS.
    // SAFETY: `data` is `Send + 'static` and `poll`/`drop` match `BoxedNativeFuture<F>`.
    let raw = unsafe {
        baml_rt_spawn_native_future(
            ptr::null_mut(),
            data,
            poll_boxed_native_future::<F>,
            drop_boxed_native_future::<F>,
        )
    };
    assert!(
        !raw.is_null(),
        "bex2_async_io::spawn_native requires an active BexScheduler on the calling thread"
    );
    NativeTaskHandle { raw }
}

#[cfg(feature = "hyper")]
fn spawn_native_on_gate<F>(gate: Option<&OpaqueWakeGate>, fut: F) -> NativeTaskHandle
where
    F: Future<Output = ()> + Send + 'static,
{
    let state = Box::new(BoxedNativeFuture { fut: Box::pin(fut) });
    let data = Box::into_raw(state).cast::<c_void>();
    let gate_ptr = gate.map_or(ptr::null(), OpaqueWakeGate::as_ptr);
    // SAFETY: Routes to current `OSWorker` scheduler if on-worker, else `gate`'s global queue.
    let raw = unsafe {
        baml_rt_spawn_native_future_on_gate(
            gate_ptr,
            data,
            poll_boxed_native_future::<F>,
            drop_boxed_native_future::<F>,
        )
    };
    assert!(
        !raw.is_null(),
        "BexHyperExecutor::execute requires an active BexScheduler or live SchedulerWakeGate"
    );
    NativeTaskHandle { raw }
}

/// `hyper::rt::Executor` implementation spawning stackless `NativeFutureTask`s
/// directly onto `bex2_scheduler` (capturing the owning `SchedulerWakeGate` so
/// off-worker spawns still push cleanly onto the scheduler's global queue!).
#[cfg(feature = "hyper")]
#[derive(Clone, Debug)]
pub struct BexHyperExecutor {
    gate: Option<OpaqueWakeGate>,
}

#[cfg(feature = "hyper")]
impl Default for BexHyperExecutor {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(feature = "hyper")]
impl BexHyperExecutor {
    /// Creates a new [`BexHyperExecutor`], capturing the current `OSWorker`'s
    /// `SchedulerWakeGate` if constructed inside a scheduler worker.
    #[inline]
    pub fn new() -> Self {
        Self {
            gate: OpaqueWakeGate::capture_current(),
        }
    }
}

#[cfg(feature = "hyper")]
impl<F> hyper::rt::Executor<F> for BexHyperExecutor
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    fn execute(&self, fut: F) {
        let handle = spawn_native_on_gate(self.gate.as_ref(), async move {
            let _ = fut.await;
        });
        // Dropping `handle` detaches the `NativeFutureTask` so it runs to completion.
        drop(handle);
    }
}

// ============================================================================
// Standalone Fallback Timer Wheel (Only Used Outside Any Live BexScheduler)
// ============================================================================

struct FallbackTimerWheel {
    next_id: AtomicU64,
    state: Mutex<BTreeMap<(u64, u64), Arc<SleepState>>>,
    cv: Condvar,
}

impl FallbackTimerWheel {
    fn global() -> &'static Self {
        static WHEEL: OnceLock<FallbackTimerWheel> = OnceLock::new();
        WHEEL.get_or_init(|| {
            let wheel = FallbackTimerWheel {
                next_id: AtomicU64::new(1),
                state: Mutex::new(BTreeMap::new()),
                cv: Condvar::new(),
            };
            // Spawn one lazy daemon thread on first standalone timer use (never touches `BlockingPool`!).
            let _ = std::thread::Builder::new()
                .name("bex2-fallback-timer".to_string())
                .spawn(|| {
                    let w = FallbackTimerWheel::global();
                    w.run_loop();
                });
            wheel
        })
    }

    fn insert(&self, deadline_ns: u64, sleep: Arc<SleepState>) -> u64 {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let mut map = self.state.lock().unwrap();
        let prev_first = map.first_key_value().map(|(&(d, _), _)| d);
        map.insert((deadline_ns, id), sleep);
        if prev_first.is_none_or(|first| deadline_ns < first) {
            self.cv.notify_one();
        }
        id
    }

    fn cancel(&self, deadline_ns: u64, id: u64) {
        let mut map = self.state.lock().unwrap();
        let _ = map.remove(&(deadline_ns, id));
    }

    fn run_loop(&self) {
        loop {
            let mut expired = Vec::new();
            {
                let mut map = self.state.lock().unwrap();
                loop {
                    let Some((&(deadline_ns, _), _)) = map.first_key_value() else {
                        map = self.cv.wait(map).unwrap();
                        continue;
                    };
                    // SAFETY: Monotonic nanosecond clock.
                    let now = unsafe { baml_rt_monotonic_now_ns() };
                    if now >= deadline_ns {
                        while let Some((&(d, _), _)) = map.first_key_value() {
                            if d > now {
                                break;
                            }
                            if let Some((_, s)) = map.pop_first() {
                                expired.push(s);
                            }
                        }
                        break;
                    }
                    let wait = Duration::from_nanos(deadline_ns - now);
                    let (g, _) = self.cv.wait_timeout(map, wait).unwrap();
                    map = g;
                }
            }
            for s in expired {
                s.fired.store(true, Ordering::Release);
                let waker = s.waker.lock().unwrap().take();
                if let Some(w) = waker {
                    w.wake();
                }
            }
        }
    }
}

// ============================================================================
// BexHyperTimer & BexSleep (hyper::rt::Timer + Cancellable Indexed Timer Heap)
// ============================================================================

struct SleepState {
    deadline_ns: u64,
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

/// Zero-Tokio cancellable sleep future backed directly by `bex2_scheduler`'s indexed
/// 4-ary timer heaps (`baml_rt_arm_native_timer_cancellable` / `baml_rt_cancel_native_timer`).
///
/// Dropping a pending `BexSleep` cancels its timer entry in `O(log_4 N)` (`NB-60`)!
/// Implements [`hyper::rt::Sleep`] (`Send + Sync + Future<Output = ()>`).
pub struct BexSleep {
    state: Arc<SleepState>,
    gate: Option<OpaqueWakeGate>,
    armed: AtomicBool,
    sched_timer_handle: AtomicU64,
    fallback_id: AtomicU64,
}

impl BexSleep {
    fn new_with_gate(duration: Duration, gate: Option<OpaqueWakeGate>) -> Self {
        // SAFETY: Read-only monotonic nanosecond clock exported by `bex2_runtime`.
        let now = unsafe { baml_rt_monotonic_now_ns() };
        let dur_ns = u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX);
        let deadline_ns = now.saturating_add(dur_ns);
        Self {
            state: Arc::new(SleepState {
                deadline_ns,
                fired: AtomicBool::new(dur_ns == 0),
                waker: Mutex::new(None),
            }),
            gate: gate.or_else(OpaqueWakeGate::capture_current),
            armed: AtomicBool::new(false),
            sched_timer_handle: AtomicU64::new(0),
            fallback_id: AtomicU64::new(0),
        }
    }

    /// Creates a [`BexSleep`] completing after `duration`.
    pub fn for_duration(duration: Duration) -> Self {
        Self::new_with_gate(duration, None)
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
        if self.armed.swap(true, Ordering::AcqRel) {
            return;
        }
        let cloned = Arc::clone(&self.state);
        let raw = Arc::into_raw(cloned).cast_mut().cast::<c_void>();
        let gate_ptr = self
            .gate
            .as_ref()
            .map_or(ptr::null(), OpaqueWakeGate::as_ptr);
        // SAFETY: Arms on current `OSWorker` heap if on-worker, else `gate_ptr`'s `external_timers`.
        let handle = unsafe {
            baml_rt_arm_native_timer_cancellable(
                ptr::null_mut(),
                gate_ptr,
                self.state.deadline_ns,
                sleep_timer_callback,
                raw,
            )
        };
        if handle != 0 {
            self.sched_timer_handle.store(handle, Ordering::Release);
        } else {
            // Completely outside any live `BexScheduler` (standalone unit tests): register
            // on the single dedicated cancellable fallback wheel (never `BlockingPool`!).
            // SAFETY: `baml_rt_arm_native_timer_cancellable` did not consume `raw` when returning `0`.
            let fallback_state = unsafe { Arc::from_raw(raw.cast::<SleepState>()) };
            let id = FallbackTimerWheel::global().insert(self.state.deadline_ns, fallback_state);
            self.fallback_id.store(id, Ordering::Release);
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
        let handle = self.sched_timer_handle.swap(0, Ordering::AcqRel);
        if handle != 0 {
            let gate_ptr = self
                .gate
                .as_ref()
                .map_or(ptr::null(), OpaqueWakeGate::as_ptr);
            // SAFETY: Cancels timer in $O(\log_4 N)$; returns `1` iff removed BEFORE firing.
            if unsafe { baml_rt_cancel_native_timer(ptr::null_mut(), gate_ptr, handle) } != 0 {
                // Reclaim the strong `Arc<SleepState>` reference transferred into `TimerTarget::ctx`.
                // SAFETY: Matches the exact `Arc::into_raw` performed in `ensure_armed`, and
                // `self.state` still holds our own reference until the end of `Drop`.
                unsafe { Arc::decrement_strong_count(Arc::as_ptr(&self.state)) };
            }
        }
        let fb_id = self.fallback_id.swap(0, Ordering::AcqRel);
        if fb_id != 0 {
            FallbackTimerWheel::global().cancel(self.state.deadline_ns, fb_id);
        }
    }
}

/// `hyper::rt::Timer` implementation backed by `bex2_scheduler`'s cancellable 4-ary timer heaps.
#[cfg(feature = "hyper")]
#[derive(Clone, Debug)]
pub struct BexHyperTimer {
    gate: Option<OpaqueWakeGate>,
}

#[cfg(feature = "hyper")]
impl Default for BexHyperTimer {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(feature = "hyper")]
impl BexHyperTimer {
    /// Creates a new [`BexHyperTimer`], capturing the current `OSWorker`'s
    /// `SchedulerWakeGate` so off-worker timers route to `external_timers`.
    #[inline]
    pub fn new() -> Self {
        Self {
            gate: OpaqueWakeGate::capture_current(),
        }
    }
}

#[cfg(feature = "hyper")]
impl hyper::rt::Timer for BexHyperTimer {
    fn sleep(&self, duration: Duration) -> Pin<Box<dyn hyper::rt::Sleep>> {
        Box::pin(BexSleep::new_with_gate(duration, self.gate.clone()))
    }

    fn sleep_until(&self, deadline: Instant) -> Pin<Box<dyn hyper::rt::Sleep>> {
        let dur = deadline.saturating_duration_since(Instant::now());
        Box::pin(BexSleep::new_with_gate(dur, self.gate.clone()))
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

/// Single wall-clock deadline shared across multi-phase connection setup
/// (TCP connect, optional proxy `CONNECT` tunnel, and optional TLS handshake).
#[derive(Clone, Copy, Debug)]
pub struct ConnectDeadline {
    deadline: Instant,
    limit: Duration,
}

impl ConnectDeadline {
    /// Starts a new connect deadline expiring `limit` from now.
    #[must_use]
    pub fn start(limit: Duration) -> Self {
        Self {
            deadline: Instant::now() + limit,
            limit,
        }
    }

    /// Returns the original configured timeout limit.
    #[must_use]
    pub const fn limit(&self) -> Duration {
        self.limit
    }

    /// Returns the remaining duration before expiry, or `None` if already elapsed.
    #[must_use]
    pub fn remaining(&self) -> Option<Duration> {
        let rem = self.deadline.saturating_duration_since(Instant::now());
        (!rem.is_zero()).then_some(rem)
    }

    /// Runs `fut` bounded by the remaining time on this deadline.
    ///
    /// # Errors
    /// Returns [`Elapsed`] if the deadline has already expired or expires before
    /// `fut` resolves.
    pub async fn run<F: Future>(&self, fut: F) -> Result<F::Output, Elapsed> {
        let Some(rem) = self.remaining() else {
            return Err(Elapsed);
        };
        let out = timeout(rem, fut).await?;
        if self.remaining().is_none() {
            return Err(Elapsed);
        }
        Ok(out)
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
