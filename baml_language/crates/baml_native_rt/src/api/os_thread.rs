//! Dedicated OS threads (`OsThread`), pinned `!Send` state (`Pinned<T>`),
//! and portable event-loop handoff (`LoopContext` / `LoopComplete`).
//!
//! On native targets, `OsThread` delegates to the process-wide mailbox engine
//! exported by `bex2_runtime` via C-ABI symbols so independent packages always
//! share one `OsThread::main()` (OS Thread 0). On `wasm32`, `OsThread` and
//! `Pinned<T>` compile to a zero-overhead single-threaded `RefCell` slab with
//! non-blocking `enter_loop_async`.

#[cfg(not(target_arch = "wasm32"))]
use std::sync::{Condvar, OnceLock};
use std::{
    any::Any,
    cell::RefCell,
    collections::HashMap,
    error::Error,
    ffi::c_void,
    fmt,
    future::Future,
    marker::PhantomData,
    panic::{AssertUnwindSafe, catch_unwind},
    pin::Pin,
    ptr,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    task::{Context, Poll, Waker},
};

use super::{BamlType, Cast, Decode, Depth, Expected, IntoBaml, ReadOwned, Roots};
use crate::{__glue::RawVal, BamlCtx};

// ============================================================================
// Public Error Types
// ============================================================================

/// Error returned when acquiring or driving OS Thread 0 (`OsThread::main()`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MainThreadError {
    /// BAML does not own the process entrypoint (e.g. embedded in Go, Python, Node, C).
    Unavailable,
    /// Another package already owns the active event loop via `enter_loop_async`.
    AlreadyInLoop,
    /// The main thread has already shut down.
    ShutDown,
}

impl fmt::Display for MainThreadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable => {
                f.write_str("OS main thread is unavailable in this host environment")
            }
            Self::AlreadyInLoop => f.write_str("OS thread already has an active event loop"),
            Self::ShutDown => f.write_str("OS main thread has already shut down"),
        }
    }
}

impl Error for MainThreadError {}

/// Error returned when dispatching work to a pinned OS thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThreadError {
    /// The target `OsThread` has exited or shut down.
    Stopped,
    /// Synchronous `Pinned::with` was called re-entrantly on the same slot while already borrowed.
    ReentrantBorrow,
    /// The closure panicked while executing on the `OsThread` (the thread stays alive).
    Panicked(String),
    /// A previous call panicked while mutating this `Pinned<T>` slot; the slot is poisoned.
    Poisoned,
}

impl fmt::Display for ThreadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stopped => f.write_str("target OS thread has stopped"),
            Self::ReentrantBorrow => {
                f.write_str("re-entrant synchronous borrow of the same Pinned<T> slot")
            }
            Self::Panicked(msg) => write!(f, "closure panicked on OS thread: {msg}"),
            Self::Poisoned => f.write_str("Pinned<T> slot is poisoned after an earlier panic"),
        }
    }
}

impl Error for ThreadError {}

// ============================================================================
// Panic Payload Extraction & Thread-Local Pinned<T> Slab
// ============================================================================

fn safe_drop_panic_payload(payload: Box<dyn Any + Send>) {
    if let Err(secondary) = catch_unwind(AssertUnwindSafe(move || drop(payload))) {
        std::mem::forget(secondary);
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn guard_extern_c(f: impl FnOnce()) {
    if let Err(payload) = catch_unwind(AssertUnwindSafe(f)) {
        safe_drop_panic_payload(payload);
    }
}

fn extract_panic_message(payload: Box<dyn Any + Send>) -> String {
    let msg = if let Some(s) = payload.downcast_ref::<&'static str>() {
        (*s).to_owned()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "panic".to_owned()
    };
    safe_drop_panic_payload(payload);
    msg
}

struct SlabEntry {
    value: Option<Box<dyn Any>>,
    borrowed: bool,
    poisoned: bool,
    destroy_on_release: bool,
}

thread_local! {
    static PINNED_SLAB: RefCell<HashMap<u64, SlabEntry>> = RefCell::new(HashMap::new());
}

static NEXT_SLOT_ID: AtomicU64 = AtomicU64::new(1);

#[inline]
fn alloc_slot_id() -> u64 {
    NEXT_SLOT_ID.fetch_add(1, Ordering::Relaxed)
}

fn insert_slab_value<T: 'static>(value: T) -> u64 {
    let slot_id = alloc_slot_id();
    let _ = PINNED_SLAB.try_with(|slab| {
        slab.borrow_mut().insert(
            slot_id,
            SlabEntry {
                value: Some(Box::new(value)),
                borrowed: false,
                poisoned: false,
                destroy_on_release: false,
            },
        );
    });
    slot_id
}

fn with_slab_inline<T: 'static, R>(
    slot_id: u64,
    f: impl FnOnce(&mut T) -> R,
) -> Result<R, ThreadError> {
    // Take `value` out while marking `borrowed = true`, then drop the `RefCell`
    // borrow guard before invoking `f` so `f` can access OTHER `Pinned<U>` slots
    // on this same thread (and re-entrant access to the SAME slot returns
    // `Err(ThreadError::ReentrantBorrow)` cleanly instead of panicking `RefCell`).
    let mut boxed = PINNED_SLAB
        .try_with(|slab| {
            let mut map = slab.borrow_mut();
            let Some(entry) = map.get_mut(&slot_id) else {
                return Err(ThreadError::Stopped);
            };
            if entry.poisoned {
                return Err(ThreadError::Poisoned);
            }
            if entry.borrowed {
                return Err(ThreadError::ReentrantBorrow);
            }
            entry.borrowed = true;
            entry.value.take().ok_or(ThreadError::Stopped)
        })
        .unwrap_or(Err(ThreadError::Stopped))?;

    let result = catch_unwind(AssertUnwindSafe(|| {
        let val = boxed
            .downcast_mut::<T>()
            .expect("Pinned<T> slab type mismatch");
        f(val)
    }));

    let panicked = result.is_err();
    let mut deferred_drop: Option<Box<dyn Any>> = Some(boxed);
    let _ = PINNED_SLAB.try_with(|slab| {
        let mut map = slab.borrow_mut();
        let should_remove = if let Some(entry) = map.get_mut(&slot_id) {
            if entry.destroy_on_release {
                true
            } else {
                entry.value = deferred_drop.take();
                entry.borrowed = false;
                if panicked {
                    entry.poisoned = true;
                }
                false
            }
        } else {
            false
        };
        if should_remove {
            let _ = map.remove(&slot_id);
        }
    });
    // Drop `boxed` outside `PINNED_SLAB`'s `RefCell` borrow if `Pinned<T>` was
    // destroyed while borrowed (e.g., nested `drain()` / modal run loop) or TLS
    // is already tearing down.
    if let Some(to_drop) = deferred_drop
        && let Err(p) = catch_unwind(AssertUnwindSafe(move || drop(to_drop)))
    {
        safe_drop_panic_payload(p);
    }

    match result {
        Ok(out) => Ok(out),
        Err(payload) => Err(ThreadError::Panicked(extract_panic_message(payload))),
    }
}

/// Removes `slot_id` from the current thread's slab and drops its value, or
/// marks it `destroy_on_release` if currently borrowed on this thread's stack.
fn destroy_slab_inline(slot_id: u64) {
    let removed = PINNED_SLAB
        .try_with(|slab| {
            let mut map = slab.borrow_mut();
            if let Some(entry) = map.get_mut(&slot_id)
                && entry.borrowed
            {
                entry.destroy_on_release = true;
                return None;
            }
            map.remove(&slot_id)
        })
        .ok()
        .flatten();
    if let Some(entry) = removed
        && let Err(p) = catch_unwind(AssertUnwindSafe(move || drop(entry.value)))
    {
        safe_drop_panic_payload(p);
    }
}

// ============================================================================
// Lightweight Zero-Dependency Oneshot (Sync + Async + Cancellation-Aware)
// ============================================================================

struct OneshotState<T> {
    value: Option<T>,
    waker: Option<Waker>,
    receiver_dropped: bool,
    sender_dropped: bool,
}

struct OneshotShared<T> {
    state: Mutex<OneshotState<T>>,
    #[cfg(not(target_arch = "wasm32"))]
    cv: Condvar,
}

struct OneshotTx<T> {
    shared: Arc<OneshotShared<T>>,
    sent: bool,
}
struct OneshotRx<T>(Arc<OneshotShared<T>>);

fn oneshot<T>() -> (OneshotTx<T>, OneshotRx<T>) {
    let shared = Arc::new(OneshotShared {
        state: Mutex::new(OneshotState {
            value: None,
            waker: None,
            receiver_dropped: false,
            sender_dropped: false,
        }),
        #[cfg(not(target_arch = "wasm32"))]
        cv: Condvar::new(),
    });
    (
        OneshotTx {
            shared: Arc::clone(&shared),
            sent: false,
        },
        OneshotRx(shared),
    )
}

impl<T> OneshotTx<T> {
    #[cfg(not(target_arch = "wasm32"))]
    #[inline]
    fn is_closed(&self) -> bool {
        self.shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .receiver_dropped
    }

    fn send(mut self, val: T) {
        self.sent = true;
        let (waker, dropped_val) = {
            let mut st = self
                .shared
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if st.receiver_dropped {
                st.sender_dropped = true;
                (None, Some(val))
            } else {
                st.value = Some(val);
                st.sender_dropped = true;
                #[cfg(not(target_arch = "wasm32"))]
                self.shared.cv.notify_one();
                (st.waker.take(), None)
            }
        };
        // Drop unsent value outside the lock (if cancelled mid-run, drops on the OsThread!).
        drop(dropped_val);
        if let Some(w) = waker {
            w.wake();
        }
    }
}

impl<T> Drop for OneshotTx<T> {
    fn drop(&mut self) {
        if self.sent {
            return;
        }
        let waker = {
            let mut st = self
                .shared
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if st.sender_dropped {
                return;
            }
            st.sender_dropped = true;
            #[cfg(not(target_arch = "wasm32"))]
            self.shared.cv.notify_one();
            st.waker.take()
        };
        if let Some(w) = waker {
            w.wake();
        }
    }
}

impl<T> OneshotRx<T> {
    #[cfg(not(target_arch = "wasm32"))]
    fn recv_blocking(self) -> Option<T> {
        let mut st = self.0.state.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(v) = st.value.take() {
                return Some(v);
            }
            if st.sender_dropped {
                return None;
            }
            st = self.0.cv.wait(st).unwrap_or_else(PoisonError::into_inner);
        }
    }
}

impl<T> Future for OneshotRx<T> {
    type Output = Option<T>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let old_waker = {
            let mut st = self.0.state.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(v) = st.value.take() {
                return Poll::Ready(Some(v));
            }
            if st.sender_dropped {
                return Poll::Ready(None);
            }
            st.waker.replace(cx.waker().clone())
        };
        drop(old_waker);
        Poll::Pending
    }
}

impl<T> Drop for OneshotRx<T> {
    fn drop(&mut self) {
        let (waker, val) = {
            let mut st = self.0.state.lock().unwrap_or_else(PoisonError::into_inner);
            st.receiver_dropped = true;
            (st.waker.take(), st.value.take())
        };
        drop(waker);
        drop(val);
    }
}

// ============================================================================
// Native FFI Declarations (Backed by `bex2_runtime` / `bex2_scheduler`)
// ============================================================================

mod value_ffi {
    use std::ffi::c_void;

    use crate::{__glue::RawVal, BamlCtx};

    unsafe extern "C" {
        #[cfg(not(target_arch = "wasm32"))]
        pub(super) fn baml_native_rt_os_thread_from_raw(val: *const RawVal) -> *const c_void;
        pub(super) fn baml_native_rt_os_thread_to_raw(
            ctx: *mut BamlCtx,
            handle: *const c_void,
            out: *mut RawVal,
        );
        pub(super) fn baml_native_rt_os_thread_matches(val: *const RawVal) -> u8;
        pub(super) fn baml_native_rt_os_thread_type_object(ctx: *mut BamlCtx, out: *mut RawVal);
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod native_ffi {
    use std::{ffi::c_void, sync::Arc};

    pub(super) type CallbackFn = unsafe extern "C" fn(*mut c_void);

    pub(super) const CLAIM_LOOP_OK: u8 = 0;
    pub(super) const CLAIM_LOOP_ALREADY_IN_LOOP: u8 = 1;

    unsafe extern "C" {
        pub(super) fn baml_native_rt_os_thread_spawn(
            name_ptr: *const u8,
            name_len: usize,
            stack_size: usize,
        ) -> *const c_void;
        pub(super) fn baml_native_rt_os_thread_main() -> *const c_void;
        pub(super) fn baml_native_rt_os_thread_clone(handle: *const c_void) -> *const c_void;
        pub(super) fn baml_native_rt_os_thread_drop(handle: *const c_void);
        pub(super) fn baml_native_rt_os_thread_is_current(handle: *const c_void) -> u8;
        pub(super) fn baml_native_rt_os_thread_post(
            handle: *const c_void,
            run_fn: CallbackFn,
            drop_fn: CallbackFn,
            data: *mut c_void,
        ) -> u8;
        pub(super) fn baml_native_rt_os_thread_claim_loop(handle: *const c_void) -> u8;
        pub(super) fn baml_native_rt_os_thread_set_active_loop_wake(
            handle: *const c_void,
            wake_fn: Option<CallbackFn>,
            drop_fn: Option<CallbackFn>,
            data: *mut c_void,
        ) -> u8;
        pub(super) fn baml_native_rt_os_thread_finish_loop(handle: *const c_void);
        pub(super) fn baml_native_rt_os_thread_drain(handle: *const c_void);
    }

    pub(super) unsafe extern "C" fn run_boxed_closure<F: FnOnce() + Send + 'static>(
        data: *mut c_void,
    ) {
        super::guard_extern_c(|| {
            let f = unsafe { Box::from_raw(data.cast::<F>()) };
            f();
        });
    }

    pub(super) unsafe extern "C" fn drop_boxed_closure<F: Send + 'static>(data: *mut c_void) {
        super::guard_extern_c(|| {
            drop(unsafe { Box::from_raw(data.cast::<F>()) });
        });
    }

    pub(super) unsafe extern "C" fn call_arc_wake<W: Fn() + Send + Sync + 'static>(
        data: *mut c_void,
    ) {
        super::guard_extern_c(|| {
            let w = unsafe { &*data.cast::<W>() };
            w();
        });
    }

    pub(super) unsafe extern "C" fn drop_arc_wake<W: Send + Sync + 'static>(data: *mut c_void) {
        super::guard_extern_c(|| {
            drop(unsafe { Arc::from_raw(data.cast::<W>()) });
        });
    }
}

// ============================================================================
// WASM32 Single-Threaded State
// ============================================================================

#[cfg(target_arch = "wasm32")]
mod wasm_state {
    use std::{cell::Cell, sync::OnceLock};

    use super::OsThread;

    thread_local! {
        pub(super) static IN_LOOP: Cell<bool> = const { Cell::new(false) };
    }

    pub(super) static WASM_MAIN: OnceLock<OsThread> = OnceLock::new();
}

// ============================================================================
// LoopContext & LoopComplete
// ============================================================================

type FinishCallback = Box<dyn FnOnce() + Send>;

/// Completion handle for non-blocking loops (`wasm32`); automatically triggered on
/// native when `run_loop` returns.
#[derive(Clone)]
pub struct LoopComplete {
    finished: Arc<AtomicBool>,
    on_finish: Arc<Mutex<Option<FinishCallback>>>,
}

impl fmt::Debug for LoopComplete {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoopComplete")
            .field("finished", &self.finished.load(Ordering::Acquire))
            .finish_non_exhaustive()
    }
}

impl LoopComplete {
    fn new(on_finish: Option<FinishCallback>) -> Self {
        Self {
            finished: Arc::new(AtomicBool::new(false)),
            on_finish: Arc::new(Mutex::new(on_finish)),
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn disarm(&self) {
        self.finished.store(true, Ordering::Release);
        let cb = self
            .on_finish
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        drop(cb);
    }

    /// Marks the event loop finished.
    ///
    /// On `wasm32`, this restores idle state and resolves `enter_loop_async`.
    /// On native targets, loop lifecycle is owned by `run_loop` returning, so
    /// calling `finish()` early is a safe no-op.
    pub fn finish(&self) {
        if !self.finished.swap(true, Ordering::AcqRel) {
            let cb = self
                .on_finish
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take();
            if let Some(cb) = cb {
                cb();
            }
        }
    }
}

/// Passed into [`OsThread::enter_loop_async`] setup closure.
///
/// Supports both blocking native loops (`winit::EventLoop::run_app`) and non-blocking
/// `wasm32` browser loops (`winit::platform::web::EventLoopExtWebSys::spawn_app`).
pub struct LoopContext {
    drain_fn: Arc<dyn Fn() + Send + Sync>,
    complete: LoopComplete,
}

impl fmt::Debug for LoopContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoopContext")
            .field("complete", &self.complete)
            .finish_non_exhaustive()
    }
}

impl LoopContext {
    /// Drains all pending jobs and ready BAML task slices queued on this `OsThread`.
    ///
    /// Must be invoked on this `OsThread` when `wake` fires on Linux / `wasm32`
    /// (on macOS and Windows, `OsThread::main()` also pumps automatically via the OS main queue).
    pub fn drain(&self) -> Arc<dyn Fn() + Send + Sync> {
        Arc::clone(&self.drain_fn)
    }

    /// Returns a completion handle for non-blocking loops (e.g. `wasm32`).
    pub fn complete_handle(&self) -> LoopComplete {
        self.complete.clone()
    }
}

// ============================================================================
// OsThreadBuilder & OsThread
// ============================================================================

/// Builder for configuring a dedicated [`OsThread`]'s OS name and stack size.
#[derive(Debug, Default)]
pub struct OsThreadBuilder {
    name: Option<String>,
    stack_size: Option<usize>,
}

impl OsThreadBuilder {
    /// Sets the OS thread name.
    #[must_use]
    pub fn name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// Sets the OS thread stack size in bytes (e.g. `8 * 1024 * 1024` for `boa_engine`).
    #[must_use]
    pub fn stack_size(mut self, bytes: usize) -> Self {
        self.stack_size = Some(bytes);
        self
    }

    /// Spawns the configured dedicated OS thread.
    ///
    /// On `wasm32`, returns a handle backed by the single browser main thread.
    pub fn spawn(self) -> OsThread {
        #[cfg(target_arch = "wasm32")]
        {
            let _ = self;
            OsThread {}
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let (name_ptr, name_len) = match self.name.as_deref() {
                Some(n) => (n.as_ptr(), n.len()),
                None => (ptr::null(), 0),
            };
            let stack = self.stack_size.unwrap_or(0);
            let raw =
                unsafe { native_ffi::baml_native_rt_os_thread_spawn(name_ptr, name_len, stack) };
            assert!(!raw.is_null(), "failed to spawn OsThread");
            OsThread { raw }
        }
    }
}

/// Handle to a dedicated OS thread with a FIFO job + BAML-task mailbox.
///
/// Cheaply cloneable, `Send + Sync + 'static`.
pub struct OsThread {
    #[cfg(not(target_arch = "wasm32"))]
    raw: *const c_void,
}

// SAFETY: The underlying `Arc<OsThreadHandle>` is `Send + Sync + 'static`.
unsafe impl Send for OsThread {}
// SAFETY: The underlying `Arc<OsThreadHandle>` is `Send + Sync + 'static`.
unsafe impl Sync for OsThread {}

impl Clone for OsThread {
    #[inline]
    fn clone(&self) -> Self {
        #[cfg(target_arch = "wasm32")]
        {
            Self {}
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let raw = unsafe { native_ffi::baml_native_rt_os_thread_clone(self.raw) };
            Self { raw }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for OsThread {
    #[inline]
    fn drop(&mut self) {
        unsafe { native_ffi::baml_native_rt_os_thread_drop(self.raw) };
    }
}

impl PartialEq for OsThread {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        #[cfg(target_arch = "wasm32")]
        {
            let _ = other;
            true
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.raw == other.raw
        }
    }
}

impl Eq for OsThread {}

impl fmt::Debug for OsThread {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        #[cfg(target_arch = "wasm32")]
        {
            f.debug_struct("OsThread").field("wasm", &true).finish()
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            f.debug_struct("OsThread")
                .field("handle", &self.raw)
                .finish()
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
static MAIN_THREAD_HANDLE: OnceLock<OsThread> = OnceLock::new();

impl OsThread {
    /// Spawns a new dedicated OS thread with default stack size.
    ///
    /// Matches BAML's `baml.sys.OsThread.new(name = ...)`.
    /// On `wasm32`, returns a handle backed by the single browser main thread.
    pub fn new(name: impl Into<String>) -> Self {
        Self::builder().name(name).spawn()
    }

    /// Alias for [`OsThread::new`]. Spawns a new dedicated OS thread with default stack size.
    ///
    /// On `wasm32`, returns a handle backed by the single browser main thread.
    pub fn spawn(name: impl Into<String>) -> Self {
        Self::new(name)
    }

    /// Builder for configuring thread name and OS stack size (e.g. 8 MiB for `boa_engine`).
    pub fn builder() -> OsThreadBuilder {
        OsThreadBuilder::default()
    }

    /// Returns the runtime-owned singleton for OS Thread 0 (`main`),
    /// or `Err(MainThreadError::Unavailable)` on embedded/bridge hosts.
    ///
    /// On `wasm32`, always succeeds and returns the browser main thread handle.
    pub fn main() -> Result<&'static OsThread, MainThreadError> {
        #[cfg(target_arch = "wasm32")]
        {
            Ok(wasm_state::WASM_MAIN.get_or_init(|| OsThread {}))
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            if let Some(existing) = MAIN_THREAD_HANDLE.get() {
                return Ok(existing);
            }
            let raw = unsafe { native_ffi::baml_native_rt_os_thread_main() };
            if raw.is_null() {
                return Err(MainThreadError::Unavailable);
            }
            let candidate = OsThread { raw };
            Ok(MAIN_THREAD_HANDLE.get_or_init(|| candidate))
        }
    }

    /// Returns `true` if the current OS thread IS this `OsThread`.
    #[inline]
    pub fn is_current(&self) -> bool {
        #[cfg(target_arch = "wasm32")]
        {
            true
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            unsafe { native_ffi::baml_native_rt_os_thread_is_current(self.raw) != 0 }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[inline]
    fn finish_loop_raw(&self) {
        unsafe { native_ffi::baml_native_rt_os_thread_finish_loop(self.raw) };
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[inline]
    fn drain_raw(&self) {
        unsafe { native_ffi::baml_native_rt_os_thread_drain(self.raw) };
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn post_closure<F: FnOnce() + Send + 'static>(&self, f: F) -> Result<(), F> {
        let boxed = Box::new(f);
        let data = Box::into_raw(boxed).cast::<c_void>();
        let ok = unsafe {
            native_ffi::baml_native_rt_os_thread_post(
                self.raw,
                native_ffi::run_boxed_closure::<F>,
                native_ffi::drop_boxed_closure::<F>,
                data,
            )
        };
        if ok != 0 {
            Ok(())
        } else {
            // Reclaim ownership cleanly when the thread has already stopped.
            let reclaimed = unsafe { Box::from_raw(data.cast::<F>()) };
            Err(*reclaimed)
        }
    }

    /// Runs `f` synchronously on this `OsThread` and blocks the caller until it returns.
    ///
    /// Fast path: if `self.is_current()`, executes `f` inline with zero channel hop.
    ///
    /// Passing a `!Send` BAML GC handle such as [`crate::api::Ref`] into `run` is
    /// rejected at compile time:
    ///
    /// ```compile_fail,E0277
    /// use baml_native_rt::api::{OsThread, Ref, Str};
    ///
    /// fn reject_ref<'a>(t: &OsThread, r: Ref<'a, Str>) {
    ///     let _ = t.run(move || { std::hint::black_box(r); });
    /// }
    /// ```
    pub fn run<R: Send + 'static>(
        &self,
        f: impl FnOnce() -> R + Send + 'static,
    ) -> Result<R, ThreadError> {
        if self.is_current() {
            return catch_unwind(AssertUnwindSafe(f))
                .map_err(|p| ThreadError::Panicked(extract_panic_message(p)));
        }
        #[cfg(target_arch = "wasm32")]
        {
            unreachable!("is_current() is always true on wasm32")
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let (tx, rx) = oneshot::<Result<R, ThreadError>>();
            let posted = self.post_closure(move || {
                if tx.is_closed() {
                    return;
                }
                let res = catch_unwind(AssertUnwindSafe(f))
                    .map_err(|p| ThreadError::Panicked(extract_panic_message(p)));
                tx.send(res);
            });
            if posted.is_err() {
                return Err(ThreadError::Stopped);
            }
            rx.recv_blocking().unwrap_or(Err(ThreadError::Stopped))
        }
    }

    /// Runs `f` on this `OsThread` asynchronously, parking the calling BAML task
    /// instead of blocking a `BexScheduler` worker.
    ///
    /// Fast path: if `self.is_current()`, executes `f` inline with zero channel hop.
    #[cfg_attr(
        target_arch = "wasm32",
        allow(clippy::unused_async, clippy::unused_async_trait_impl)
    )]
    pub async fn run_async<R: Send + 'static>(
        &self,
        f: impl FnOnce() -> R + Send + 'static,
    ) -> Result<R, ThreadError> {
        if self.is_current() {
            return catch_unwind(AssertUnwindSafe(f))
                .map_err(|p| ThreadError::Panicked(extract_panic_message(p)));
        }
        #[cfg(target_arch = "wasm32")]
        {
            unreachable!("is_current() is always true on wasm32")
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let (tx, rx) = oneshot::<Result<R, ThreadError>>();
            let posted = self.post_closure(move || {
                if tx.is_closed() {
                    return;
                }
                let res = catch_unwind(AssertUnwindSafe(f))
                    .map_err(|p| ThreadError::Panicked(extract_panic_message(p)));
                tx.send(res);
            });
            if posted.is_err() {
                return Err(ThreadError::Stopped);
            }
            rx.await.unwrap_or(Err(ThreadError::Stopped))
        }
    }

    /// Constructs a `!Send` value `T` directly on this `OsThread` and returns a
    /// `Send + Sync + 'static` [`Pinned<T>`] handle.
    pub fn pin<T: 'static>(
        &self,
        init: impl FnOnce() -> T + Send + 'static,
    ) -> Result<Pinned<T>, ThreadError> {
        let thread = self.clone();
        self.run(move || {
            let slot_id = insert_slab_value(init());
            Pinned {
                thread,
                slot_id,
                _marker: PhantomData,
            }
        })
    }

    /// Async variant of [`Self::pin`].
    pub async fn pin_async<T: 'static>(
        &self,
        init: impl FnOnce() -> T + Send + 'static,
    ) -> Result<Pinned<T>, ThreadError> {
        let thread = self.clone();
        self.run_async(move || {
            let slot_id = insert_slab_value(init());
            Pinned {
                thread,
                slot_id,
                _marker: PhantomData,
            }
        })
        .await
    }

    /// Fallible variant of [`Self::pin`].
    pub fn try_pin<T: 'static, E: Send + 'static>(
        &self,
        init: impl FnOnce() -> Result<T, E> + Send + 'static,
    ) -> Result<Result<Pinned<T>, E>, ThreadError> {
        let thread = self.clone();
        self.run(move || {
            init().map(|val| {
                let slot_id = insert_slab_value(val);
                Pinned {
                    thread,
                    slot_id,
                    _marker: PhantomData,
                }
            })
        })
    }

    /// Fallible variant of [`Self::pin_async`].
    pub async fn try_pin_async<T: 'static, E: Send + 'static>(
        &self,
        init: impl FnOnce() -> Result<T, E> + Send + 'static,
    ) -> Result<Result<Pinned<T>, E>, ThreadError> {
        let thread = self.clone();
        self.run_async(move || {
            init().map(|val| {
                let slot_id = insert_slab_value(val);
                Pinned {
                    thread,
                    slot_id,
                    _marker: PhantomData,
                }
            })
        })
        .await
    }

    /// Hands this `OsThread` (typically `OsThread::main()`) over to a native or browser
    /// event loop (`winit::EventLoop::run_app`, `NSApplication::run`, `winit` `spawn_app`).
    ///
    /// Returns `Err(MainThreadError::AlreadyInLoop)` if another loop is already active.
    pub async fn enter_loop_async<W, L, E>(
        &self,
        setup: impl FnOnce(LoopContext) -> Result<(W, L), E> + Send + 'static,
    ) -> Result<Result<(), E>, MainThreadError>
    where
        W: Fn() + Send + Sync + 'static,
        L: FnOnce() + 'static,
        E: Send + 'static,
    {
        #[cfg(target_arch = "wasm32")]
        {
            if wasm_state::IN_LOOP.get() {
                return Err(MainThreadError::AlreadyInLoop);
            }
            wasm_state::IN_LOOP.set(true);

            let (tx, rx) = oneshot::<Result<Result<(), E>, MainThreadError>>();
            let tx_slot = Arc::new(Mutex::new(Some(tx)));
            let tx_finish = Arc::clone(&tx_slot);
            // Keep `IN_LOOP` claimed until `setup` + `run_loop` return even if user code
            // calls `complete_handle().finish()` synchronously during launch.
            let launching = Arc::new(AtomicBool::new(true));
            let early_finished = Arc::new(AtomicBool::new(false));
            let launching_cb = Arc::clone(&launching);
            let early_finished_cb = Arc::clone(&early_finished);
            let complete = LoopComplete::new(Some(Box::new(move || {
                if launching_cb.load(Ordering::Acquire) {
                    early_finished_cb.store(true, Ordering::Release);
                    return;
                }
                wasm_state::IN_LOOP.set(false);
                if let Some(tx) = tx_finish
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .take()
                {
                    tx.send(Ok(Ok(())));
                }
            })));
            let ctx = LoopContext {
                drain_fn: Arc::new(|| {}),
                complete: complete.clone(),
            };

            let setup_res = catch_unwind(AssertUnwindSafe(|| setup(ctx)));
            match setup_res {
                Ok(Ok((_wake, run_loop))) => {
                    // Non-blocking on wasm32: `run_loop` registers browser callbacks and returns;
                    // `in_loop` stays `true` until `complete_handle.finish()` is called.
                    let run_res = catch_unwind(AssertUnwindSafe(run_loop));
                    launching.store(false, Ordering::Release);
                    if let Err(payload) = run_res {
                        complete.disarm();
                        wasm_state::IN_LOOP.set(false);
                        safe_drop_panic_payload(payload);
                        return Err(MainThreadError::ShutDown);
                    }
                    if early_finished.load(Ordering::Acquire) {
                        wasm_state::IN_LOOP.set(false);
                        if let Some(tx) = tx_slot
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .take()
                        {
                            tx.send(Ok(Ok(())));
                        }
                    }
                    rx.await.unwrap_or(Err(MainThreadError::ShutDown))
                }
                Ok(Err(err)) => {
                    launching.store(false, Ordering::Release);
                    complete.disarm();
                    wasm_state::IN_LOOP.set(false);
                    Ok(Err(err))
                }
                Err(payload) => {
                    launching.store(false, Ordering::Release);
                    complete.disarm();
                    wasm_state::IN_LOOP.set(false);
                    safe_drop_panic_payload(payload);
                    Err(MainThreadError::ShutDown)
                }
            }
        }

        #[cfg(not(target_arch = "wasm32"))]
        {
            match unsafe { native_ffi::baml_native_rt_os_thread_claim_loop(self.raw) } {
                native_ffi::CLAIM_LOOP_OK => {}
                native_ffi::CLAIM_LOOP_ALREADY_IN_LOOP => {
                    return Err(MainThreadError::AlreadyInLoop);
                }
                _ => return Err(MainThreadError::ShutDown),
            }

            let (tx, rx) = oneshot::<Result<Result<(), E>, MainThreadError>>();
            let thread_for_job = self.clone();

            let posted = self.post_closure(move || {
                struct LoopCleanupGuard {
                    thread: OsThread,
                }
                impl Drop for LoopCleanupGuard {
                    fn drop(&mut self) {
                        self.thread.finish_loop_raw();
                    }
                }

                // Always release `in_loop` and restore `WakeTarget::Idle` when this job
                // exits for any reason (early cancellation, setup error/panic, or run_loop exit).
                let cleanup = LoopCleanupGuard {
                    thread: thread_for_job.clone(),
                };

                if tx.is_closed() {
                    return;
                }

                let thread_for_drain = thread_for_job.clone();
                // On native, `run_loop` returning owns loop completion; `complete_handle().finish()`
                // is a safe no-op so it can never clear `in_loop` prematurely or hijack a later loop.
                let complete = LoopComplete::new(None);
                let ctx = LoopContext {
                    drain_fn: Arc::new(move || thread_for_drain.drain_raw()),
                    complete,
                };

                let setup_res = catch_unwind(AssertUnwindSafe(|| setup(ctx)));
                let outcome = match setup_res {
                    Ok(Ok((wake, run_loop))) => {
                        let wake_arc = Arc::new(wake);
                        let wake_raw = Arc::into_raw(wake_arc).cast_mut().cast::<c_void>();
                        let activated = unsafe {
                            native_ffi::baml_native_rt_os_thread_set_active_loop_wake(
                                thread_for_job.raw,
                                Some(native_ffi::call_arc_wake::<W>),
                                Some(native_ffi::drop_arc_wake::<W>),
                                wake_raw,
                            ) != 0
                        };
                        if !activated {
                            Err(MainThreadError::ShutDown)
                        } else {
                            match catch_unwind(AssertUnwindSafe(run_loop)) {
                                Ok(()) => Ok(Ok(())),
                                Err(payload) => {
                                    safe_drop_panic_payload(payload);
                                    Err(MainThreadError::ShutDown)
                                }
                            }
                        }
                    }
                    Ok(Err(err)) => Ok(Err(err)),
                    Err(payload) => {
                        safe_drop_panic_payload(payload);
                        Err(MainThreadError::ShutDown)
                    }
                };
                // Finish loop BEFORE sending reply so an immediate sequential `enter_loop_async`
                // on the caller observes `in_loop == false`.
                drop(cleanup);
                tx.send(outcome);
            });

            if posted.is_err() {
                self.finish_loop_raw();
                return Err(MainThreadError::ShutDown);
            }

            rx.await.unwrap_or(Err(MainThreadError::ShutDown))
        }
    }
}

// ============================================================================
// BAML <-> Rust Value Marshaling (`baml.sys.OsThread` <-> `OsThread`)
// ============================================================================

unsafe impl BamlType for OsThread {
    type Ref<'a> = Self;
    type Held<'s> = Self;
    type Arg<'h> = Self;

    const EXACT: bool = true;

    unsafe fn type_object(ctx: *mut BamlCtx) -> RawVal {
        let mut out = RawVal::NULL;
        unsafe { value_ffi::baml_native_rt_os_thread_type_object(ctx, &raw mut out) };
        out
    }
}

unsafe impl Cast for OsThread {
    unsafe fn matches(raw: RawVal) -> bool {
        unsafe { value_ffi::baml_native_rt_os_thread_matches(&raw const raw) != 0 }
    }
}

unsafe impl<C: Copy> Decode<C> for OsThread {
    unsafe fn decode(_cx: C, raw: RawVal) -> Self {
        #[cfg(target_arch = "wasm32")]
        {
            let _ = raw;
            Self {}
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let handle = unsafe { value_ffi::baml_native_rt_os_thread_from_raw(&raw const raw) };
            assert!(
                !handle.is_null(),
                "expected a `baml.sys.OsThread` value from BAML"
            );
            Self { raw: handle }
        }
    }
}

unsafe impl ReadOwned<Self> for OsThread {
    unsafe fn read(raw: RawVal, _depth: Depth) -> Self {
        unsafe { Self::decode((), raw) }
    }
}

unsafe impl IntoBaml<Self> for OsThread {
    unsafe fn encode(self, roots: Roots, expected: Expected) -> RawVal {
        unsafe { IntoBaml::<Self>::encode(&self, roots, expected) }
    }
}

unsafe impl IntoBaml<OsThread> for &OsThread {
    unsafe fn encode(self, roots: Roots, _expected: Expected) -> RawVal {
        let mut out = RawVal::NULL;
        #[cfg(target_arch = "wasm32")]
        let handle: *const c_void = ptr::null();
        #[cfg(not(target_arch = "wasm32"))]
        let handle: *const c_void = self.raw;
        unsafe { value_ffi::baml_native_rt_os_thread_to_raw(roots.ctx, handle, &raw mut out) };
        out
    }
}

// ============================================================================
// Pinned<T>
// ============================================================================

/// A `Send + Sync + 'static` handle to a `!Send` value `T` living in a
/// thread-local slab on one [`OsThread`].
///
/// `Pinned<T>` is invariant in `T`:
///
/// ```compile_fail,E0308
/// use baml_native_rt::api::Pinned;
///
/// fn reject_covariant_fn(p: Pinned<for<'a> fn(&'a str)>) -> Pinned<fn(&'static str)> {
///     p
/// }
/// ```
pub struct Pinned<T: 'static> {
    thread: OsThread,
    slot_id: u64,
    // `fn(T) -> T` is `Send + Sync` regardless of `T` AND invariant in `T`,
    // preventing safe subtyping coercions (e.g. higher-ranked `fn` pointers) from
    // triggering a runtime `TypeId` mismatch in `PINNED_SLAB`.
    _marker: PhantomData<fn(T) -> T>,
}

impl<T: 'static> fmt::Debug for Pinned<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Pinned")
            .field("thread", &self.thread)
            .field("slot_id", &self.slot_id)
            .finish()
    }
}

impl<T: 'static> Pinned<T> {
    /// Borrows `&mut T` exclusively on its owning [`OsThread`] (sync).
    ///
    /// Fast path: if `self.thread.is_current()`, borrows inline with zero thread hop.
    ///
    /// Passing a `!Send` BAML GC handle such as [`crate::api::Ref`] into `with` is
    /// rejected at compile time:
    ///
    /// ```compile_fail,E0277
    /// use baml_native_rt::api::{Pinned, Ref, Str};
    ///
    /// fn reject_ref<'a>(p: &Pinned<i32>, r: Ref<'a, Str>) {
    ///     let _ = p.with(move |_| { std::hint::black_box(r); });
    /// }
    /// ```
    pub fn with<R: Send + 'static>(
        &self,
        f: impl FnOnce(&mut T) -> R + Send + 'static,
    ) -> Result<R, ThreadError> {
        let slot_id = self.slot_id;
        if self.thread.is_current() {
            return with_slab_inline::<T, R>(slot_id, f);
        }
        #[cfg(target_arch = "wasm32")]
        {
            unreachable!("is_current() is always true on wasm32")
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let (tx, rx) = oneshot::<Result<R, ThreadError>>();
            let posted = self.thread.post_closure(move || {
                if tx.is_closed() {
                    return;
                }
                let res = with_slab_inline::<T, R>(slot_id, f);
                tx.send(res);
            });
            if posted.is_err() {
                return Err(ThreadError::Stopped);
            }
            rx.recv_blocking().unwrap_or(Err(ThreadError::Stopped))
        }
    }

    /// Borrows `&mut T` exclusively on its owning [`OsThread`] (async, parks calling BAML task).
    ///
    /// Fast path: if `self.thread.is_current()`, borrows inline with zero thread hop.
    #[cfg_attr(
        target_arch = "wasm32",
        allow(clippy::unused_async, clippy::unused_async_trait_impl)
    )]
    pub async fn with_async<R: Send + 'static>(
        &self,
        f: impl FnOnce(&mut T) -> R + Send + 'static,
    ) -> Result<R, ThreadError> {
        let slot_id = self.slot_id;
        if self.thread.is_current() {
            return with_slab_inline::<T, R>(slot_id, f);
        }
        #[cfg(target_arch = "wasm32")]
        {
            unreachable!("is_current() is always true on wasm32")
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let (tx, rx) = oneshot::<Result<R, ThreadError>>();
            let posted = self.thread.post_closure(move || {
                if tx.is_closed() {
                    return;
                }
                let res = with_slab_inline::<T, R>(slot_id, f);
                tx.send(res);
            });
            if posted.is_err() {
                return Err(ThreadError::Stopped);
            }
            rx.await.unwrap_or(Err(ThreadError::Stopped))
        }
    }

    /// Returns the owning [`OsThread`].
    #[inline]
    pub fn thread(&self) -> &OsThread {
        &self.thread
    }
}

impl<T: 'static> Drop for Pinned<T> {
    fn drop(&mut self) {
        let slot_id = self.slot_id;
        #[cfg(target_arch = "wasm32")]
        {
            destroy_slab_inline(slot_id);
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            if self.thread.is_current() {
                destroy_slab_inline(slot_id);
                return;
            }
            // Non-blocking: enqueues `Destroy(slot_id)` on `self.thread` and wakes it.
            // Never calls `thread::join()` and never waits for a reply, so `Heap::user_drops` never stalls.
            let _ = self.thread.post_closure(move || {
                destroy_slab_inline(slot_id);
            });
        }
    }
}
