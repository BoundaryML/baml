//! Dedicated OS thread mailbox (`OsThreadHandle` / `OsThreadInner`) and process-wide
//! OS Thread 0 (`MAIN_THREAD`) coordinator.
//!
//! Shared across:
//! - `bex2_runtime` (`baml_rt_main` Thread-0 inversion & C-ABI exports for `baml_native_rt`),
//! - `bex2_scheduler` (`baml.sys.OsThread` and `spawn with thread { ... }` task routing), and
//! - `baml_native_rt` (Rust `OsThread`, `Pinned<T>`, and `enter_loop_async` across all packages).
//!
//! Keeping the single process-wide `MAIN_THREAD` static here (exposed via C-ABI symbols
//! from `bex2_runtime`) guarantees that independent user packages compiled into separate
//! crates or staticlibs always target the exact same OS Thread 0 instance.

#[cfg(not(stackless))]
use std::sync::Weak;
use std::{
    collections::VecDeque,
    ffi::c_void,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Condvar, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, ThreadId},
};

#[cfg(not(stackless))]
use crate::{scheduler::BexScheduler, task::BexTask};

/// C-ABI callback invoked on the target `OsThread` to execute a queued job.
pub type OsThreadCallbackFn = unsafe extern "C" fn(*mut c_void);

/// C-ABI callback invoked if a queued job must be dropped without executing (e.g. thread stopped).
pub type OsThreadDropFn = unsafe extern "C" fn(*mut c_void);

/// Status codes returned by [`OsThreadInner::claim_loop`].
pub const CLAIM_LOOP_OK: u8 = 0;
pub const CLAIM_LOOP_ALREADY_IN_LOOP: u8 = 1;
pub const CLAIM_LOOP_SHUT_DOWN: u8 = 2;

/// Single process-wide OS Thread 0 handle, initialized ONLY by standalone process
/// entrypoints (`baml_rt_main`). Embedded/bridge hosts leave this uninitialized so
/// `OsThread::main()` returns `Unavailable`.
static MAIN_THREAD: OnceLock<Arc<OsThreadHandle>> = OnceLock::new();

// ============================================================================
// OS-Native Main-Queue Pumping (macOS libdispatch / Windows HWND_MESSAGE)
// ============================================================================

#[cfg(all(target_os = "macos", not(stackless)))]
mod macos_dispatch {
    use std::ffi::c_void;

    unsafe extern "C" {
        static _dispatch_main_q: c_void;
        fn dispatch_async_f(
            queue: *const c_void,
            context: *mut c_void,
            work: unsafe extern "C" fn(*mut c_void),
        );
    }

    #[inline]
    pub(super) unsafe fn dispatch_main_async_f(
        context: *mut c_void,
        work: unsafe extern "C" fn(*mut c_void),
    ) {
        unsafe {
            dispatch_async_f(&raw const _dispatch_main_q, context, work);
        }
    }
}

#[cfg(all(target_os = "macos", not(stackless)))]
unsafe extern "C" fn macos_main_queue_drain_trampoline(ctx: *mut c_void) {
    if ctx.is_null() {
        return;
    }
    // SAFETY: Paired with `Arc::into_raw` in `schedule_loop_wake`.
    let inner = unsafe { Arc::from_raw(ctx.cast::<OsThreadInner>()) };
    if inner.is_current() {
        inner.drain_pending();
    }
}

#[cfg(all(target_os = "windows", not(stackless)))]
mod win32_pump {
    use std::{
        ffi::c_void,
        ptr,
        sync::atomic::{AtomicUsize, Ordering},
    };

    use super::OsThreadInner;

    const WM_APP: u32 = 0x8000;
    const WM_BAML_OS_THREAD_DRAIN: u32 = WM_APP + 0x42;
    const HWND_MESSAGE: isize = -3;
    const GWLP_USERDATA: i32 = -21;

    #[repr(C)]
    struct WndClassW {
        style: u32,
        lpfn_wnd_proc: unsafe extern "system" fn(isize, u32, usize, isize) -> isize,
        cb_cls_extra: i32,
        cb_wnd_extra: i32,
        h_instance: isize,
        h_icon: isize,
        h_cursor: isize,
        hbr_background: isize,
        lpsz_menu_name: *const u16,
        lpsz_class_name: *const u16,
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn RegisterClassW(wc: *const WndClassW) -> u16;
        fn CreateWindowExW(
            dw_ex_style: u32,
            lp_class_name: *const u16,
            lp_window_name: *const u16,
            dw_style: u32,
            x: i32,
            y: i32,
            n_width: i32,
            n_height: i32,
            h_wnd_parent: isize,
            h_menu: isize,
            h_instance: isize,
            lp_param: *mut c_void,
        ) -> isize;
        fn DefWindowProcW(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> isize;
        fn PostMessageW(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> i32;
        fn SetWindowLongPtrW(hwnd: isize, n_index: i32, dw_new_long: isize) -> isize;
        fn GetWindowLongPtrW(hwnd: isize, n_index: i32) -> isize;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleW(lp_module_name: *const u16) -> isize;
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: isize,
        msg: u32,
        wparam: usize,
        lparam: isize,
    ) -> isize {
        if msg == WM_BAML_OS_THREAD_DRAIN {
            let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const OsThreadInner;
            if !ptr.is_null() {
                let inner = unsafe { &*ptr };
                if inner.is_current() {
                    inner.drain_pending();
                }
            }
            return 0;
        }
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    pub struct Win32MessageWindow {
        hwnd: AtomicUsize,
    }

    impl Win32MessageWindow {
        pub const fn new() -> Self {
            Self {
                hwnd: AtomicUsize::new(0),
            }
        }

        /// Lazily creates the hidden `HWND_MESSAGE` window on Thread 0.
        pub fn ensure_created(&self, inner: &OsThreadInner) {
            debug_assert!(inner.is_main);
            if self.hwnd.load(Ordering::Acquire) != 0 {
                return;
            }
            let class_name: Vec<u16> = "BamlOsThreadPump\0".encode_utf16().collect();
            let h_instance = unsafe { GetModuleHandleW(ptr::null()) };
            let wc = WndClassW {
                style: 0,
                lpfn_wnd_proc: wnd_proc,
                cb_cls_extra: 0,
                cb_wnd_extra: 0,
                h_instance,
                h_icon: 0,
                h_cursor: 0,
                hbr_background: 0,
                lpsz_menu_name: ptr::null(),
                lpsz_class_name: class_name.as_ptr(),
            };
            unsafe {
                let _ = RegisterClassW(&raw const wc);
                let hwnd = CreateWindowExW(
                    0,
                    class_name.as_ptr(),
                    ptr::null(),
                    0,
                    0,
                    0,
                    0,
                    0,
                    HWND_MESSAGE,
                    0,
                    h_instance,
                    ptr::null_mut(),
                );
                if hwnd != 0 {
                    SetWindowLongPtrW(
                        hwnd,
                        GWLP_USERDATA,
                        ptr::from_ref(inner) as isize,
                    );
                    self.hwnd.store(hwnd as usize, Ordering::Release);
                }
            }
        }

        pub fn post_drain(&self) {
            let hwnd = self.hwnd.load(Ordering::Acquire) as isize;
            if hwnd != 0 {
                unsafe {
                    let _ = PostMessageW(hwnd, WM_BAML_OS_THREAD_DRAIN, 0, 0);
                }
            }
        }
    }
}

// ============================================================================
// Mailbox Types
// ============================================================================

struct CustomWake {
    wake_fn: OsThreadCallbackFn,
    drop_fn: Option<OsThreadDropFn>,
    data: *mut c_void,
}

// SAFETY: Custom wake closures are required by the public API to be `Send + Sync + 'static`.
unsafe impl Send for CustomWake {}
// SAFETY: Custom wake closures are required by the public API to be `Send + Sync + 'static`.
unsafe impl Sync for CustomWake {}

impl CustomWake {
    #[inline]
    fn wake(&self) {
        let _ = catch_unwind(AssertUnwindSafe(|| unsafe {
            (self.wake_fn)(self.data);
        }));
    }
}

impl Drop for CustomWake {
    fn drop(&mut self) {
        if let Some(drop_fn) = self.drop_fn {
            let _ = catch_unwind(AssertUnwindSafe(|| unsafe {
                drop_fn(self.data);
            }));
        }
    }
}

enum WakeTarget {
    Idle,
    ActiveLoop {
        custom_wake: Option<Arc<CustomWake>>,
        use_os_main_queue: bool,
    },
}

enum MailboxItem {
    Callback {
        run: OsThreadCallbackFn,
        drop_only: OsThreadDropFn,
        data: *mut c_void,
    },
    #[cfg(not(stackless))]
    ResumeBamlTask {
        sched: Weak<BexScheduler>,
        task: *mut BexTask,
    },
}

// SAFETY: Callbacks transfer `Send` payloads and `BexTask` pointers transfer exclusive runnable ownership.
unsafe impl Send for MailboxItem {}

impl MailboxItem {
    fn drop_without_running(self) {
        match self {
            Self::Callback {
                drop_only, data, ..
            } => {
                let _ = catch_unwind(AssertUnwindSafe(|| unsafe {
                    drop_only(data);
                }));
            }
            #[cfg(not(stackless))]
            Self::ResumeBamlTask { .. } => {}
        }
    }
}

struct MailboxState {
    queue: VecDeque<MailboxItem>,
    wake_target: WakeTarget,
    in_loop: bool,
    stopped: bool,
    shutdown_requested: bool,
}

/// Core mailbox and lifecycle state for a dedicated OS thread (either OS Thread 0
/// or a spawned `OsThread`).
pub struct OsThreadInner {
    thread_id: OnceLock<ThreadId>,
    is_main: bool,
    drain_scheduled: AtomicBool,
    in_loop_flag: AtomicBool,
    state: Mutex<MailboxState>,
    cv: Condvar,
    #[cfg(all(target_os = "windows", not(stackless)))]
    win32_pump: win32_pump::Win32MessageWindow,
}

// SAFETY: All interior state is synchronized via `Mutex`, `Condvar`, `OnceLock`, and atomics.
unsafe impl Send for OsThreadInner {}
// SAFETY: All interior state is synchronized via `Mutex`, `Condvar`, `OnceLock`, and atomics.
unsafe impl Sync for OsThreadInner {}

/// User-facing refcounted handle to an [`OsThreadInner`].
///
/// For non-main spawned OS threads, dropping the last [`OsThreadHandle`] signals
/// the background OS thread to drain any remaining queued items (such as `Pinned<T>`
/// `Destroy` jobs) and exit cleanly without leaking OS threads.
pub struct OsThreadHandle {
    inner: Arc<OsThreadInner>,
}

impl Drop for OsThreadHandle {
    fn drop(&mut self) {
        if !self.inner.is_main {
            self.inner.request_shutdown();
        }
    }
}

impl OsThreadHandle {
    #[inline]
    pub fn inner(&self) -> &Arc<OsThreadInner> {
        &self.inner
    }

    #[inline]
    pub fn is_current(&self) -> bool {
        self.inner.is_current()
    }

    #[inline]
    pub fn is_main(&self) -> bool {
        self.inner.is_main
    }

    #[inline]
    pub fn is_in_loop(&self) -> bool {
        self.inner.is_in_loop()
    }

    #[inline]
    pub fn request_shutdown(&self) {
        self.inner.request_shutdown();
    }

    #[inline]
    pub fn pump_until_shutdown(&self) {
        self.inner.pump_until_shutdown();
    }

    #[cfg(not(stackless))]
    #[inline]
    pub fn enqueue_baml_task(&self, sched: Weak<BexScheduler>, task: *mut BexTask) -> bool {
        self.inner.enqueue_baml_task(sched, task)
    }
}

impl OsThreadInner {
    fn new(is_main: bool) -> Arc<Self> {
        Arc::new(Self {
            thread_id: OnceLock::new(),
            is_main,
            drain_scheduled: AtomicBool::new(false),
            in_loop_flag: AtomicBool::new(false),
            state: Mutex::new(MailboxState {
                queue: VecDeque::new(),
                wake_target: WakeTarget::Idle,
                in_loop: false,
                stopped: false,
                shutdown_requested: false,
            }),
            cv: Condvar::new(),
            #[cfg(all(target_os = "windows", not(stackless)))]
            win32_pump: win32_pump::Win32MessageWindow::new(),
        })
    }

    #[inline]
    pub fn is_current(&self) -> bool {
        #[cfg(target_arch = "wasm32")]
        {
            true
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.thread_id
                .get()
                .is_some_and(|&id| id == thread::current().id())
        }
    }

    #[inline]
    pub fn is_in_loop(&self) -> bool {
        self.in_loop_flag.load(Ordering::Acquire)
    }

    /// Signals this thread's idle loop to exit once all queued items have been drained.
    pub fn request_shutdown(&self) {
        let mut state = self.state.lock().unwrap();
        state.shutdown_requested = true;
        self.cv.notify_all();
    }

    /// Posts a type-erased C-ABI callback onto this thread's FIFO mailbox.
    ///
    /// Returns `true` if enqueued (ownership of `data` transferred to the mailbox),
    /// or `false` if this thread has already stopped (caller retains ownership of `data`).
    pub fn post_callback(
        self: &Arc<Self>,
        run: OsThreadCallbackFn,
        drop_only: OsThreadDropFn,
        data: *mut c_void,
    ) -> bool {
        self.enqueue_item(MailboxItem::Callback {
            run,
            drop_only,
            data,
        })
    }

    /// Enqueues a pinned BAML task onto this thread's FIFO mailbox.
    #[cfg(not(stackless))]
    pub fn enqueue_baml_task(self: &Arc<Self>, sched: Weak<BexScheduler>, task: *mut BexTask) -> bool {
        self.enqueue_item(MailboxItem::ResumeBamlTask { sched, task })
    }

    fn enqueue_item(self: &Arc<Self>, item: MailboxItem) -> bool {
        let active_wake = {
            let mut state = self.state.lock().unwrap();
            if state.stopped {
                return false;
            }
            state.queue.push_back(item);
            match &state.wake_target {
                WakeTarget::Idle => {
                    self.cv.notify_one();
                    None
                }
                WakeTarget::ActiveLoop {
                    custom_wake,
                    use_os_main_queue,
                } => Some((custom_wake.clone(), *use_os_main_queue)),
            }
        };

        if let Some((custom_wake, use_os_main_queue)) = active_wake {
            self.schedule_loop_wake(custom_wake, use_os_main_queue);
        }
        true
    }

    fn schedule_loop_wake(
        self: &Arc<Self>,
        custom_wake: Option<Arc<CustomWake>>,
        use_os_main_queue: bool,
    ) {
        // Coalesce bursts into a single wakeup; paired with `SeqCst` clear in `drain_pending`.
        if self.drain_scheduled.swap(true, Ordering::SeqCst) {
            return;
        }
        if use_os_main_queue {
            #[cfg(all(target_os = "macos", not(stackless)))]
            {
                let raw = Arc::into_raw(Arc::clone(self));
                unsafe {
                    macos_dispatch::dispatch_main_async_f(
                        raw.cast_mut().cast::<c_void>(),
                        macos_main_queue_drain_trampoline,
                    );
                }
            }
            #[cfg(all(target_os = "windows", not(stackless)))]
            {
                self.win32_pump.post_drain();
            }
        }
        if let Some(wake) = custom_wake {
            wake.wake();
        }
    }

    /// Atomically claims the `enter_loop_async` slot for this `OsThread`.
    pub fn claim_loop(&self) -> u8 {
        let mut state = self.state.lock().unwrap();
        if state.stopped {
            return CLAIM_LOOP_SHUT_DOWN;
        }
        if state.in_loop {
            return CLAIM_LOOP_ALREADY_IN_LOOP;
        }
        state.in_loop = true;
        self.in_loop_flag.store(true, Ordering::Release);
        CLAIM_LOOP_OK
    }

    /// Transitions this `OsThread` into `WakeTarget::ActiveLoop`, enabling OS main-queue
    /// pumping (on macOS/Windows main thread) and optional custom `wake`, and triggers
    /// an immediate wakeup if items were already queued while `setup` ran.
    pub fn set_active_loop_wake(
        self: &Arc<Self>,
        wake_fn: Option<OsThreadCallbackFn>,
        drop_fn: Option<OsThreadDropFn>,
        data: *mut c_void,
    ) {
        #[cfg(all(target_os = "windows", not(stackless)))]
        if self.is_main && self.is_current() {
            self.win32_pump.ensure_created(self);
        }

        let custom_wake = wake_fn.map(|wf| {
            Arc::new(CustomWake {
                wake_fn: wf,
                drop_fn,
                data,
            })
        });
        let use_os_main_queue = self.is_main;

        let has_pending = {
            let mut state = self.state.lock().unwrap();
            self.drain_scheduled.store(false, Ordering::SeqCst);
            state.wake_target = WakeTarget::ActiveLoop {
                custom_wake: custom_wake.clone(),
                use_os_main_queue,
            };
            !state.queue.is_empty()
        };

        if has_pending {
            self.schedule_loop_wake(custom_wake, use_os_main_queue);
        }
    }

    /// Restores this `OsThread` from `ActiveLoop` back to `Idle` and clears `in_loop`.
    pub fn finish_loop(&self) {
        let old_target = {
            let mut state = self.state.lock().unwrap();
            let prev = std::mem::replace(&mut state.wake_target, WakeTarget::Idle);
            state.in_loop = false;
            self.in_loop_flag.store(false, Ordering::Release);
            self.drain_scheduled.store(false, Ordering::SeqCst);
            if !state.queue.is_empty() || state.shutdown_requested {
                self.cv.notify_all();
            }
            prev
        };
        // Drop old `CustomWake` outside the mailbox lock.
        drop(old_target);
    }

    /// Drains all currently queued callbacks and ready BAML task slices on this `OsThread`.
    ///
    /// Safe to invoke re-entrantly (e.g. from nested modal Cocoa run loops like `NSOpenPanel`).
    pub fn drain_pending(&self) {
        if !self.is_current() {
            return;
        }
        loop {
            // Clear BEFORE checking the queue so any concurrent push re-arms a wake,
            // and so nested modal loops triggered inside `execute_item` receive fresh wakes.
            self.drain_scheduled.store(false, Ordering::SeqCst);
            let item = {
                let mut state = self.state.lock().unwrap();
                state.queue.pop_front()
            };
            let Some(item) = item else {
                break;
            };
            Self::execute_item(item);
        }
    }

    fn execute_item(item: MailboxItem) {
        match item {
            MailboxItem::Callback { run, data, .. } => {
                let _ = catch_unwind(AssertUnwindSafe(|| unsafe {
                    run(data);
                }));
            }
            #[cfg(not(stackless))]
            MailboxItem::ResumeBamlTask { sched, task } => {
                if let Some(sched) = sched.upgrade() {
                    let _ = catch_unwind(AssertUnwindSafe(|| {
                        sched.run_pinned_task_step(task);
                    }));
                }
            }
        }
    }

    /// Main idle mailbox loop for OS Thread 0 and spawned `OsThread`s.
    ///
    /// Sleeps on `Condvar` at 0% CPU when empty; drains remaining items before returning
    /// once `shutdown_requested` is set.
    pub fn pump_until_shutdown(&self) {
        debug_assert!(self.is_current());
        loop {
            let next = {
                let mut state = self.state.lock().unwrap();
                loop {
                    if let Some(item) = state.queue.pop_front() {
                        break Some(item);
                    }
                    if state.shutdown_requested {
                        state.stopped = true;
                        break None;
                    }
                    state = self.cv.wait(state).unwrap();
                }
            };
            match next {
                Some(item) => Self::execute_item(item),
                None => break,
            }
        }

        // Drop any stragglers that raced before `stopped = true` (none expected, belt-and-suspenders).
        let remaining: Vec<MailboxItem> = {
            let mut state = self.state.lock().unwrap();
            state.stopped = true;
            state.queue.drain(..).collect()
        };
        for item in remaining {
            item.drop_without_running();
        }
    }
}

// ============================================================================
// Public Constructors & Global MAIN_THREAD Accessors
// ============================================================================

/// Initializes the process-wide `MAIN_THREAD` singleton bound to the calling OS thread
/// (must be called on OS Thread 0 by `baml_rt_main`).
pub fn init_main_thread() -> Arc<OsThreadHandle> {
    let handle = MAIN_THREAD.get_or_init(|| {
        let inner = OsThreadInner::new(true);
        let _ = inner.thread_id.set(thread::current().id());
        Arc::new(OsThreadHandle { inner })
    });
    Arc::clone(handle)
}

/// Returns the process-wide `MAIN_THREAD` handle if initialized (standalone native binaries),
/// or `None` on embedded/bridge hosts where BAML does not own `main()`.
/// On `wasm32`, always returns the browser main thread handle.
#[inline]
pub fn main_thread() -> Option<Arc<OsThreadHandle>> {
    #[cfg(target_arch = "wasm32")]
    {
        Some(init_main_thread())
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        MAIN_THREAD.get().map(Arc::clone)
    }
}

/// Spawns a new dedicated OS thread with an optional name and stack size (in bytes).
/// On `wasm32`, returns a handle backed by the single browser main thread.
pub fn spawn_os_thread(
    name: Option<&str>,
    stack_size: Option<usize>,
) -> std::io::Result<Arc<OsThreadHandle>> {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (name, stack_size);
        return Ok(init_main_thread());
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let inner = OsThreadInner::new(false);
        let inner_bg = Arc::clone(&inner);

        // Wait for the spawned thread to publish its `ThreadId` before returning the handle
        // so `is_current()` is guaranteed initialized immediately.
        let ready = Arc::new((Mutex::new(false), Condvar::new()));
        let ready_bg = Arc::clone(&ready);

        let mut builder = thread::Builder::new();
        if let Some(n) = name {
            builder = builder.name(n.to_owned());
        }
        if let Some(sz) = stack_size
            && sz > 0
        {
            builder = builder.stack_size(sz);
        }

        builder.spawn(move || {
            let _ = inner_bg.thread_id.set(thread::current().id());
            {
                let (lock, cv) = &*ready_bg;
                let mut done = lock.lock().unwrap();
                *done = true;
                cv.notify_one();
            }
            inner_bg.pump_until_shutdown();
        })?;

        {
            let (lock, cv) = &*ready;
            let mut done = lock.lock().unwrap();
            while !*done {
                done = cv.wait(done).unwrap();
            }
        }

        Ok(Arc::new(OsThreadHandle { inner }))
    }
}
