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

#[cfg(all(unix, not(stackless)))]
pub struct ThreadAltStackGuard {
    _buf: Box<[u8]>,
    // `sigaltstack` is per-thread; prevent moving the guard to another OS thread before drop.
    _not_send: std::marker::PhantomData<*mut ()>,
}

#[cfg(all(unix, not(stackless)))]
impl Drop for ThreadAltStackGuard {
    fn drop(&mut self) {
        let disable = libc::stack_t {
            ss_sp: std::ptr::null_mut(),
            ss_size: 0,
            ss_flags: libc::SS_DISABLE,
        };
        unsafe {
            let _ = libc::sigaltstack(&raw const disable, std::ptr::null_mut());
        }
    }
}

/// Installs a 256 KiB per-thread POSIX `sigaltstack` so `SA_ONSTACK` fiber
/// guard-page crash handlers do not double-fault on worker 0 or spawned `OsThread`s.
#[cfg(all(unix, not(stackless)))]
pub fn install_thread_alt_stack() -> ThreadAltStackGuard {
    const ALT_SIZE: usize = 256 * 1024;
    let mut buf = vec![0u8; ALT_SIZE].into_boxed_slice();
    let alt = libc::stack_t {
        ss_sp: buf.as_mut_ptr().cast(),
        ss_size: ALT_SIZE,
        ss_flags: 0,
    };
    unsafe {
        let _ = libc::sigaltstack(&raw const alt, std::ptr::null_mut());
    }
    ThreadAltStackGuard {
        _buf: buf,
        _not_send: std::marker::PhantomData,
    }
}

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
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if ctx.is_null() {
            return;
        }
        // SAFETY: Paired with `Arc::into_raw` in `schedule_loop_wake`.
        let inner = unsafe { Arc::from_raw(ctx.cast::<OsThreadInner>()) };
        inner.os_queue_scheduled.store(false, Ordering::SeqCst);
        if inner.is_current() {
            inner.drain_pending_with_arc(Some(&inner));
        }
    }));
}

#[cfg(all(target_os = "windows", not(stackless)))]
mod win32_pump {
    use std::{
        ffi::c_void,
        panic::{AssertUnwindSafe, catch_unwind},
        ptr,
        sync::{
            OnceLock,
            atomic::{AtomicUsize, Ordering},
        },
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

    type RegisterClassWFn = unsafe extern "system" fn(*const WndClassW) -> u16;
    type CreateWindowExWFn = unsafe extern "system" fn(
        u32,
        *const u16,
        *const u16,
        u32,
        i32,
        i32,
        i32,
        i32,
        isize,
        isize,
        isize,
        *mut c_void,
    ) -> isize;
    type DefWindowProcWFn = unsafe extern "system" fn(isize, u32, usize, isize) -> isize;
    type PostMessageWFn = unsafe extern "system" fn(isize, u32, usize, isize) -> i32;
    type SetWindowLongPtrWFn = unsafe extern "system" fn(isize, i32, isize) -> isize;
    type GetWindowLongPtrWFn = unsafe extern "system" fn(isize, i32) -> isize;

    struct User32Api {
        register_class_w: RegisterClassWFn,
        create_window_ex_w: CreateWindowExWFn,
        def_window_proc_w: DefWindowProcWFn,
        post_message_w: PostMessageWFn,
        set_window_long_ptr_w: SetWindowLongPtrWFn,
        get_window_long_ptr_w: GetWindowLongPtrWFn,
    }

    static USER32: OnceLock<Option<User32Api>> = OnceLock::new();

    // Only import from `kernel32` (always linked by every Windows executable & `lld-link`);
    // load `user32.dll` lazily only when `enter_loop_async` is actually entered so headless
    // Windows CLI binaries never pull in `user32.lib` or load `user32.dll`.
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleW(lp_module_name: *const u16) -> isize;
        fn LoadLibraryW(lp_lib_file_name: *const u16) -> isize;
        fn GetProcAddress(h_module: isize, lp_proc_name: *const u8) -> *const c_void;
    }

    fn user32() -> Option<&'static User32Api> {
        USER32
            .get_or_init(|| {
                let dll: Vec<u16> = "user32.dll\0".encode_utf16().collect();
                let h = unsafe { LoadLibraryW(dll.as_ptr()) };
                if h == 0 {
                    return None;
                }
                let load = |name: &'static [u8]| -> Option<*const c_void> {
                    let p = unsafe { GetProcAddress(h, name.as_ptr()) };
                    (!p.is_null()).then_some(p)
                };
                #[cfg(target_pointer_width = "64")]
                let (set_name, get_name): (&'static [u8], &'static [u8]) =
                    (b"SetWindowLongPtrW\0", b"GetWindowLongPtrW\0");
                #[cfg(target_pointer_width = "32")]
                let (set_name, get_name): (&'static [u8], &'static [u8]) =
                    (b"SetWindowLongW\0", b"GetWindowLongW\0");
                unsafe {
                    Some(User32Api {
                        register_class_w: std::mem::transmute::<*const c_void, RegisterClassWFn>(
                            load(b"RegisterClassW\0")?,
                        ),
                        create_window_ex_w: std::mem::transmute::<*const c_void, CreateWindowExWFn>(
                            load(b"CreateWindowExW\0")?,
                        ),
                        def_window_proc_w: std::mem::transmute::<*const c_void, DefWindowProcWFn>(
                            load(b"DefWindowProcW\0")?,
                        ),
                        post_message_w: std::mem::transmute::<*const c_void, PostMessageWFn>(load(
                            b"PostMessageW\0",
                        )?),
                        set_window_long_ptr_w: std::mem::transmute::<
                            *const c_void,
                            SetWindowLongPtrWFn,
                        >(load(set_name)?),
                        get_window_long_ptr_w: std::mem::transmute::<
                            *const c_void,
                            GetWindowLongPtrWFn,
                        >(load(get_name)?),
                    })
                }
            })
            .as_ref()
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: isize,
        msg: u32,
        wparam: usize,
        lparam: isize,
    ) -> isize {
        let Some(api) = user32() else {
            return 0;
        };
        if msg == WM_BAML_OS_THREAD_DRAIN {
            let _ = catch_unwind(AssertUnwindSafe(|| {
                let ptr = unsafe { (api.get_window_long_ptr_w)(hwnd, GWLP_USERDATA) }
                    as *const OsThreadInner;
                if !ptr.is_null() {
                    // SAFETY: `ensure_created` is called only for the `'static` `MAIN_THREAD`
                    // `OnceLock` singleton, so `ptr` remains valid for the process lifetime.
                    let inner = unsafe { &*ptr };
                    inner.os_queue_scheduled.store(false, Ordering::SeqCst);
                    if inner.is_current() {
                        inner.drain_pending_with_arc(None);
                    }
                }
            }));
            return 0;
        }
        unsafe { (api.def_window_proc_w)(hwnd, msg, wparam, lparam) }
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
            let Some(api) = user32() else {
                return;
            };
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
                let _ = (api.register_class_w)(&raw const wc);
                let hwnd = (api.create_window_ex_w)(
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
                    // SAFETY: `inner` is the `'static` `MAIN_THREAD` singleton (`is_main == true`).
                    (api.set_window_long_ptr_w)(hwnd, GWLP_USERDATA, ptr::from_ref(inner) as isize);
                    self.hwnd.store(hwnd as usize, Ordering::Release);
                }
            }
        }

        pub fn post_drain(&self) -> bool {
            let hwnd = self.hwnd.load(Ordering::Acquire) as isize;
            if hwnd != 0
                && let Some(api) = user32()
            {
                unsafe { (api.post_message_w)(hwnd, WM_BAML_OS_THREAD_DRAIN, 0, 0) != 0 }
            } else {
                false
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LoopPhase {
    /// No `enter_loop_async` active or claimed.
    None,
    /// `claim_loop()` succeeded (prevents concurrent `enter_loop_async`), setup pending.
    Claimed,
    /// `set_active_loop_wake()` succeeded and `run_loop` is entering/running.
    Active,
}

struct MailboxState {
    queue: VecDeque<MailboxItem>,
    wake_target: WakeTarget,
    /// Tracks `enter_loop_async` lifecycle so `request_shutdown()` only reports an active
    /// loop once `set_active_loop_wake()` succeeds (a cancelled unstarted `claim_loop`
    /// never triggers premature `process::exit` before queued work drains).
    loop_phase: LoopPhase,
    stopped: bool,
    shutdown_requested: bool,
}

impl Drop for MailboxState {
    fn drop(&mut self) {
        for item in self.queue.drain(..) {
            item.drop_without_running();
        }
    }
}

/// Core mailbox and lifecycle state for a dedicated OS thread (either OS Thread 0
/// or a spawned `OsThread`).
pub struct OsThreadInner {
    thread_id: OnceLock<ThreadId>,
    is_main: bool,
    /// Coalesces `custom_wake` notifications; cleared in `drain_pending`.
    drain_scheduled: AtomicBool,
    /// Coalesces OS main-queue notifications (`dispatch_async_f` / `PostMessageW`);
    /// cleared ONLY inside the OS main-queue trampoline so loops draining via
    /// `custom_wake` never accumulate unbounded OS queue entries.
    #[cfg(all(any(target_os = "macos", target_os = "windows"), not(stackless)))]
    os_queue_scheduled: AtomicBool,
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
    pub fn request_shutdown(&self) -> bool {
        self.inner.request_shutdown()
    }

    #[inline]
    pub fn pump_until_shutdown(&self) {
        self.inner.pump_until_shutdown();
    }

    /// Enqueues a pinned BAML task onto this thread's FIFO mailbox.
    ///
    /// # Safety
    /// `task` must be a live, exclusively owned runnable `BexTask` belonging to `sched`.
    #[cfg(not(stackless))]
    #[inline]
    pub unsafe fn enqueue_baml_task(&self, sched: Weak<BexScheduler>, task: *mut BexTask) -> bool {
        unsafe { self.inner.enqueue_baml_task(sched, task) }
    }
}

impl OsThreadInner {
    fn new(is_main: bool) -> Arc<Self> {
        Arc::new(Self {
            thread_id: OnceLock::new(),
            is_main,
            drain_scheduled: AtomicBool::new(false),
            #[cfg(all(any(target_os = "macos", target_os = "windows"), not(stackless)))]
            os_queue_scheduled: AtomicBool::new(false),
            in_loop_flag: AtomicBool::new(false),
            state: Mutex::new(MailboxState {
                queue: VecDeque::new(),
                wake_target: WakeTarget::Idle,
                loop_phase: LoopPhase::None,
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
        #[cfg(stackless)]
        {
            true
        }
        #[cfg(not(stackless))]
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
    ///
    /// Atomically returns `true` if this thread currently has a live running event loop
    /// (`loop_phase == LoopPhase::Active`) under the mailbox lock, closing any TOCTOU
    /// race with concurrent `claim_loop()` / `set_active_loop_wake()` calls.
    pub fn request_shutdown(&self) -> bool {
        let mut state = self.state.lock().unwrap();
        state.shutdown_requested = true;
        self.cv.notify_all();
        state.loop_phase == LoopPhase::Active
    }

    /// Posts a type-erased C-ABI callback onto this thread's FIFO mailbox.
    ///
    /// Returns `true` if enqueued (ownership of `data` transferred to the mailbox),
    /// or `false` if this thread has already stopped (caller retains ownership of `data`).
    ///
    /// # Safety
    /// `data` must be valid to pass once to either `run` (on the owning OS thread) or
    /// `drop_only` (on shutdown/teardown), and must be safe to send across threads.
    pub unsafe fn post_callback(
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
    ///
    /// # Safety
    /// `task` must be a live, exclusively owned runnable `BexTask` belonging to `sched`.
    #[cfg(not(stackless))]
    pub unsafe fn enqueue_baml_task(
        self: &Arc<Self>,
        sched: Weak<BexScheduler>,
        task: *mut BexTask,
    ) -> bool {
        self.enqueue_item(MailboxItem::ResumeBamlTask { sched, task })
    }

    fn enqueue_item(self: &Arc<Self>, item: MailboxItem) -> bool {
        let wake_plan = {
            let mut state = self.state.lock().unwrap();
            if state.stopped {
                return false;
            }
            state.queue.push_back(item);
            self.reserve_wake_locked(&state)
        };

        if let Some((custom_wake, dispatch_os_queue)) = wake_plan {
            self.dispatch_reserved_wake(Some(self), custom_wake, dispatch_os_queue);
        }
        true
    }

    /// Reserves coalesced wakeups atomically under `self.state.lock()` so a delayed
    /// wake from a previous loop can never suppress the current loop's wakeup.
    fn reserve_wake_locked(&self, state: &MailboxState) -> Option<(Option<Arc<CustomWake>>, bool)> {
        match &state.wake_target {
            WakeTarget::Idle => {
                self.cv.notify_one();
                None
            }
            WakeTarget::ActiveLoop {
                custom_wake,
                use_os_main_queue,
            } => {
                #[cfg(all(any(target_os = "macos", target_os = "windows"), not(stackless)))]
                let dispatch_os_queue =
                    *use_os_main_queue && !self.os_queue_scheduled.swap(true, Ordering::SeqCst);
                #[cfg(not(all(any(target_os = "macos", target_os = "windows"), not(stackless))))]
                let dispatch_os_queue = {
                    let _ = use_os_main_queue;
                    false
                };

                let reserved_custom = if let Some(wake) = custom_wake
                    && !self.drain_scheduled.swap(true, Ordering::SeqCst)
                {
                    Some(Arc::clone(wake))
                } else {
                    None
                };

                if reserved_custom.is_some() || dispatch_os_queue {
                    Some((reserved_custom, dispatch_os_queue))
                } else {
                    None
                }
            }
        }
    }

    #[cfg_attr(
        not(all(any(target_os = "macos", target_os = "windows"), not(stackless))),
        allow(clippy::unused_self)
    )]
    fn dispatch_reserved_wake(
        &self,
        arc_self: Option<&Arc<Self>>,
        custom_wake: Option<Arc<CustomWake>>,
        dispatch_os_queue: bool,
    ) {
        if dispatch_os_queue {
            #[cfg(all(target_os = "macos", not(stackless)))]
            if let Some(arc_self) = arc_self {
                let raw = Arc::into_raw(Arc::clone(arc_self));
                unsafe {
                    macos_dispatch::dispatch_main_async_f(
                        raw.cast_mut().cast::<c_void>(),
                        macos_main_queue_drain_trampoline,
                    );
                }
            } else {
                self.os_queue_scheduled.store(false, Ordering::SeqCst);
            }
            #[cfg(all(target_os = "windows", not(stackless)))]
            {
                let _ = arc_self;
                if !self.win32_pump.post_drain() {
                    self.os_queue_scheduled.store(false, Ordering::SeqCst);
                }
            }
            #[cfg(not(all(any(target_os = "macos", target_os = "windows"), not(stackless))))]
            {
                let _ = arc_self;
            }
        }
        if let Some(wake) = custom_wake {
            wake.wake();
        }
    }

    /// Atomically claims the `enter_loop_async` slot for this `OsThread`.
    pub fn claim_loop(&self) -> u8 {
        let mut state = self.state.lock().unwrap();
        if state.stopped || state.shutdown_requested {
            return CLAIM_LOOP_SHUT_DOWN;
        }
        if state.loop_phase != LoopPhase::None {
            return CLAIM_LOOP_ALREADY_IN_LOOP;
        }
        state.loop_phase = LoopPhase::Claimed;
        self.in_loop_flag.store(true, Ordering::Release);
        CLAIM_LOOP_OK
    }

    /// Transitions this `OsThread` into `WakeTarget::ActiveLoop`, enabling OS main-queue
    /// pumping (on macOS/Windows main thread) and optional custom `wake`, and triggers
    /// an immediate wakeup if items were already queued while `setup` ran.
    ///
    /// Returns `true` if the loop is now active, or `false` if shutdown was requested
    /// before entering the loop (in which case `custom_wake` is dropped and the caller
    /// must skip `run_loop`).
    ///
    /// # Safety
    /// `data` must be valid to pass to `wake_fn` (concurrently from any thread) and
    /// consumed exactly once by `drop_fn`.
    pub unsafe fn set_active_loop_wake(
        self: &Arc<Self>,
        wake_fn: Option<OsThreadCallbackFn>,
        drop_fn: Option<OsThreadDropFn>,
        data: *mut c_void,
    ) -> bool {
        #[cfg(all(target_os = "windows", not(stackless)))]
        if self.is_main && self.is_current() {
            self.win32_pump.ensure_created(self);
        }

        let custom_wake = if let Some(wf) = wake_fn {
            Some(Arc::new(CustomWake {
                wake_fn: wf,
                drop_fn,
                data,
            }))
        } else {
            // If `wake_fn` is `None` but a `drop_fn` was supplied, free `data` immediately.
            if let Some(df) = drop_fn {
                let _ = catch_unwind(AssertUnwindSafe(|| unsafe {
                    df(data);
                }));
            }
            None
        };
        let use_os_main_queue = self.is_main;

        let (activated, old_target, wake_plan) = {
            let mut state = self.state.lock().unwrap();
            if state.shutdown_requested || state.stopped {
                (false, None, None)
            } else {
                self.drain_scheduled.store(false, Ordering::SeqCst);
                state.loop_phase = LoopPhase::Active;
                let prev = std::mem::replace(
                    &mut state.wake_target,
                    WakeTarget::ActiveLoop {
                        custom_wake: custom_wake.clone(),
                        use_os_main_queue,
                    },
                );
                let wake_plan = if state.queue.is_empty() {
                    None
                } else {
                    self.reserve_wake_locked(&state)
                };
                (true, Some(prev), wake_plan)
            }
        };
        // Drop any prior `CustomWake` (or unused `custom_wake` on shutdown) outside the lock.
        drop(old_target);
        drop(custom_wake);

        if let Some((custom_wake, dispatch_os_queue)) = wake_plan {
            self.dispatch_reserved_wake(Some(self), custom_wake, dispatch_os_queue);
        }
        activated
    }

    /// Restores this `OsThread` from `ActiveLoop` back to `Idle` and clears `in_loop`.
    pub fn finish_loop(&self) {
        let old_target = {
            let mut state = self.state.lock().unwrap();
            let prev = std::mem::replace(&mut state.wake_target, WakeTarget::Idle);
            state.loop_phase = LoopPhase::None;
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

    /// Drains up to one queue-snapshot worth of callbacks and ready BAML task slices
    /// on this `OsThread`.
    ///
    /// Bounded per call so yielding pinned tasks cannot starve native OS event loops;
    /// if items remain after the budget is exhausted, re-arms a loop wake and returns.
    /// Safe to invoke re-entrantly (e.g. from nested modal Cocoa run loops like `NSOpenPanel`).
    pub fn drain_pending(self: &Arc<Self>) {
        self.drain_pending_with_arc(Some(self));
    }

    fn drain_pending_with_arc(&self, arc_self: Option<&Arc<Self>>) {
        if !self.is_current() {
            return;
        }
        // Clear BEFORE checking the queue so any concurrent push re-arms a wake,
        // and so nested modal loops triggered inside `execute_item` receive fresh wakes.
        self.drain_scheduled.store(false, Ordering::SeqCst);
        let budget = {
            let state = self.state.lock().unwrap();
            state.queue.len()
        };
        if budget == 0 {
            return;
        }

        #[cfg(not(stackless))]
        let mut deferred_baml: Vec<MailboxItem> = Vec::new();

        for _ in 0..budget {
            let item = {
                let mut state = self.state.lock().unwrap();
                state.queue.pop_front()
            };
            let Some(item) = item else {
                break;
            };
            // Never register a nested `OSWorker` on top of an already-`SAFEPOINT_RUNNING`
            // `OSWorker` on the same OS thread (which would self-deadlock STW GC).
            // Defer `ResumeBamlTask` items until the outer step detaches while still
            // executing pure-Rust `Callback` items.
            #[cfg(not(stackless))]
            if matches!(item, MailboxItem::ResumeBamlTask { .. })
                && crate::scheduler::current_thread_has_running_pinned_mutator()
            {
                deferred_baml.push(item);
                continue;
            }
            self.execute_item(arc_self, item);
        }

        let rearm = {
            #[cfg_attr(stackless, allow(unused_mut))]
            let mut state = self.state.lock().unwrap();
            #[cfg(not(stackless))]
            let had_deferred = !deferred_baml.is_empty();
            #[cfg(not(stackless))]
            let has_runnable_now = state
                .queue
                .iter()
                .any(|item| matches!(item, MailboxItem::Callback { .. }));
            #[cfg(not(stackless))]
            for item in deferred_baml.into_iter().rev() {
                state.queue.push_front(item);
            }
            if state.queue.is_empty() {
                None
            } else {
                // If only deferred BAML tasks remain while a pinned mutator is actively
                // running on this thread, skip synchronous re-arming (a custom wake that
                // calls `drain()` inline would recurse until stack overflow). The outer
                // `execute_item` re-arms once the pinned mutator detaches.
                #[cfg(not(stackless))]
                let defer_wake = had_deferred
                    && !has_runnable_now
                    && crate::scheduler::current_thread_has_running_pinned_mutator();
                #[cfg(stackless)]
                let defer_wake = false;
                if defer_wake {
                    None
                } else {
                    self.reserve_wake_locked(&state)
                }
            }
        };
        if let Some((custom_wake, dispatch_os_queue)) = rearm {
            self.dispatch_reserved_wake(arc_self, custom_wake, dispatch_os_queue);
        }
    }

    #[cfg_attr(stackless, allow(clippy::needless_pass_by_value, clippy::unused_self))]
    fn execute_item(&self, arc_self: Option<&Arc<Self>>, item: MailboxItem) {
        #[cfg(stackless)]
        let _ = arc_self;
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
                // After the pinned mutator detaches, re-arm the loop wake if any
                // deferred BAML tasks (or newly queued items) are waiting.
                let rearm = {
                    let state = self.state.lock().unwrap();
                    if state.queue.is_empty() {
                        None
                    } else {
                        self.reserve_wake_locked(&state)
                    }
                };
                if let Some((custom_wake, dispatch_os_queue)) = rearm {
                    self.dispatch_reserved_wake(arc_self, custom_wake, dispatch_os_queue);
                }
            }
        }
    }

    /// Main idle mailbox loop for OS Thread 0 and spawned `OsThread`s.
    ///
    /// Sleeps on `Condvar` at 0% CPU when empty; drains remaining items before returning
    /// once `shutdown_requested` is set.
    pub fn pump_until_shutdown(&self) {
        assert!(
            self.is_current(),
            "OsThread::pump_until_shutdown must be called on its owning OS thread"
        );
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
                Some(item) => self.execute_item(None, item),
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
    #[cfg(stackless)]
    {
        Some(init_main_thread())
    }
    #[cfg(not(stackless))]
    {
        MAIN_THREAD.get().map(Arc::clone)
    }
}

/// Spawns a new dedicated OS thread with an optional name and stack size (in bytes).
/// On `wasm32` / stackless targets, returns a handle backed by the single main thread.
pub fn spawn_os_thread(
    name: Option<&str>,
    stack_size: Option<usize>,
) -> std::io::Result<Arc<OsThreadHandle>> {
    if let Some(n) = name
        && n.contains('\0')
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "thread name may not contain interior NUL bytes",
        ));
    }
    #[cfg(stackless)]
    {
        let _ = (name, stack_size);
        Ok(init_main_thread())
    }
    #[cfg(not(stackless))]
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
            #[cfg(unix)]
            let _alt_stack = install_thread_alt_stack();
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
