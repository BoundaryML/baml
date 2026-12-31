//! Dedicated OS threads (`baml.sys.OsThread`) and the process-wide OS Thread 0.
//!
//! Shared across:
//! - `bex2_runtime` (`baml_rt_main` Thread-0 inversion & C-ABI exports for `baml_native_rt`),
//! - `bex2_scheduler` (`baml.sys.OsThread` and `spawn with thread { ... }` task routing), and
//! - `baml_native_rt` (Rust `OsThread`, `Pinned<T>`, and `enter_loop_async` across all packages).
//!
//! Keeping the single process-wide `MAIN_THREAD` static here (exposed via C-ABI symbols
//! from `bex2_runtime`) guarantees that independent user packages compiled into separate
//! crates or staticlibs always target the exact same OS Thread 0 instance.
//!
//! Stackful builds give each thread a FIFO mailbox (`mailbox`). Stackless builds have one
//! thread, so a handle there is only an identity (`identity`).

use std::sync::{Arc, OnceLock};

#[cfg(stackless)]
pub use identity::*;
#[cfg(not(stackless))]
pub use mailbox::*;

/// Single process-wide OS Thread 0 handle. Stackful builds initialize it ONLY from standalone
/// process entrypoints (`baml_rt_main`). Embedded/bridge hosts leave it uninitialized so
/// `OsThread::main()` returns `Unavailable`.
static MAIN_THREAD: OnceLock<Arc<OsThreadHandle>> = OnceLock::new();

/// Spawns a new dedicated OS thread with an optional name and stack size (in bytes).
/// On stackless targets, returns the handle of the single thread.
pub fn spawn_os_thread(
    name: Option<&str>,
    stack_size: Option<usize>,
) -> std::io::Result<Arc<OsThreadHandle>> {
    if name.is_some_and(|n| n.contains('\0')) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "thread name may not contain interior NUL bytes",
        ));
    }
    spawn(name, stack_size)
}

#[cfg(stackless)]
mod identity {
    use std::sync::Arc;

    /// The one thread of a stackless build. Tasks pinned to it use the normal run queue.
    pub struct OsThreadHandle(());

    impl OsThreadHandle {
        #[inline]
        #[allow(clippy::unused_self)]
        pub fn is_current(&self) -> bool {
            true
        }
    }

    /// Always `Some`: the host's thread is the main thread.
    pub fn main_thread() -> Option<Arc<OsThreadHandle>> {
        let main = super::MAIN_THREAD.get_or_init(|| Arc::new(OsThreadHandle(())));
        Some(Arc::clone(main))
    }

    #[allow(clippy::unnecessary_wraps)]
    pub(super) fn spawn(
        _name: Option<&str>,
        _stack_size: Option<usize>,
    ) -> std::io::Result<Arc<OsThreadHandle>> {
        Ok(main_thread().expect("a stackless build always has a main thread"))
    }
}

#[cfg(not(stackless))]
mod mailbox {
    use std::{
        collections::VecDeque,
        ffi::c_void,
        mem,
        panic::{AssertUnwindSafe, catch_unwind},
        sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, Weak},
        thread::{self, ThreadId},
    };

    use super::MAIN_THREAD;
    use crate::{
        scheduler::{BexScheduler, current_thread_has_running_pinned_mutator},
        task::BexTask,
    };

    /// A panic cannot leave an `extern "C"` function (it aborts the process), so callers that
    /// want to survive one catch it inside the callback, as `baml_native_rt` does.
    pub type OsThreadCallbackFn = unsafe extern "C" fn(*mut c_void);

    pub type OsThreadDropFn = unsafe extern "C" fn(*mut c_void);

    /// Status codes returned by [`OsThreadHandle::claim_loop`].
    pub const CLAIM_LOOP_OK: u8 = 0;
    pub const CLAIM_LOOP_ALREADY_IN_LOOP: u8 = 1;
    pub const CLAIM_LOOP_SHUT_DOWN: u8 = 2;

    #[cfg(unix)]
    pub struct ThreadAltStackGuard {
        _buf: Box<[u8]>,
        // `sigaltstack` is per-thread; prevent moving the guard to another OS thread before drop.
        _not_send: std::marker::PhantomData<*mut ()>,
    }

    #[cfg(unix)]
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
    #[cfg(unix)]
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

    /// The OS queue that native event loops on Thread 0 already pump. It carries only "drain the
    /// mailbox" requests for `MAIN_THREAD`, so they need no payload.
    ///
    /// `prepare` runs on Thread 0 before a loop starts, and `post` runs on any thread. Both
    /// return whether a drain request can reach the loop.
    #[cfg(target_os = "macos")]
    mod os_queue {
        use std::{ffi::c_void, ptr};

        unsafe extern "C" {
            static _dispatch_main_q: c_void;
            fn dispatch_async_f(
                queue: *const c_void,
                context: *mut c_void,
                work: unsafe extern "C" fn(*mut c_void),
            );
        }

        unsafe extern "C" fn drain(_context: *mut c_void) {
            super::drain_main_thread();
        }

        pub(super) fn prepare() -> bool {
            true
        }

        pub(super) fn post() -> bool {
            // SAFETY: `_dispatch_main_q` is libdispatch's main queue, and `drain` ignores its context.
            unsafe { dispatch_async_f(&raw const _dispatch_main_q, ptr::null_mut(), drain) };
            true
        }
    }

    #[cfg(target_os = "windows")]
    mod os_queue {
        use std::{
            ffi::{CStr, c_char, c_void},
            mem, ptr,
            sync::{
                OnceLock,
                atomic::{AtomicIsize, Ordering},
            },
        };

        const WM_APP: u32 = 0x8000;
        const WM_BAML_OS_THREAD_DRAIN: u32 = WM_APP + 0x42;
        const HWND_MESSAGE: isize = -3;
        const CLASS_NAME: &CStr = c"BamlOsThreadPump";

        type WndProc = unsafe extern "system" fn(isize, u32, usize, isize) -> isize;

        #[repr(C)]
        #[derive(Default)]
        struct WndClassA {
            style: u32,
            lpfn_wnd_proc: Option<WndProc>,
            cb_cls_extra: i32,
            cb_wnd_extra: i32,
            h_instance: isize,
            h_icon: isize,
            h_cursor: isize,
            hbr_background: isize,
            lpsz_menu_name: *const c_char,
            lpsz_class_name: *const c_char,
        }

        // Only import from `kernel32` (always linked by every Windows executable & `lld-link`);
        // load `user32.dll` lazily only when `enter_loop_async` is actually entered so headless
        // Windows CLI binaries never pull in `user32.lib` or load `user32.dll`.
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetModuleHandleA(lp_module_name: *const c_char) -> isize;
            fn LoadLibraryA(lp_lib_file_name: *const c_char) -> isize;
            fn GetProcAddress(h_module: isize, lp_proc_name: *const c_char) -> *const c_void;
        }

        macro_rules! user32_api {
        ($($field:ident = $symbol:literal: fn($($arg:ty),*) -> $ret:ty;)*) => {
            struct User32Api {
                $($field: unsafe extern "system" fn($($arg),*) -> $ret,)*
            }

            impl User32Api {
                fn load() -> Option<Self> {
                    let dll = unsafe { LoadLibraryA(c"user32.dll".as_ptr()) };
                    if dll == 0 {
                        return None;
                    }
                    Some(Self {
                        $($field: {
                            let symbol = unsafe { GetProcAddress(dll, $symbol.as_ptr()) };
                            if symbol.is_null() {
                                return None;
                            }
                            // SAFETY: `symbol` is the user32 function of this name and type.
                            unsafe {
                                mem::transmute::<
                                    *const c_void,
                                    unsafe extern "system" fn($($arg),*) -> $ret,
                                >(symbol)
                            }
                        },)*
                    })
                }
            }
        };
    }

        user32_api! {
            register_class = c"RegisterClassA": fn(*const WndClassA) -> u16;
            create_window_ex = c"CreateWindowExA": fn(
                u32, *const c_char, *const c_char, u32, i32, i32, i32, i32,
                isize, isize, isize, *const c_void
            ) -> isize;
            def_window_proc = c"DefWindowProcA": fn(isize, u32, usize, isize) -> isize;
            post_message = c"PostMessageA": fn(isize, u32, usize, isize) -> i32;
        }

        fn user32() -> Option<&'static User32Api> {
            static USER32: OnceLock<Option<User32Api>> = OnceLock::new();
            USER32.get_or_init(User32Api::load).as_ref()
        }

        unsafe extern "system" fn wnd_proc(
            hwnd: isize,
            msg: u32,
            wparam: usize,
            lparam: isize,
        ) -> isize {
            if msg == WM_BAML_OS_THREAD_DRAIN {
                super::drain_main_thread();
                return 0;
            }
            let Some(api) = user32() else {
                return 0;
            };
            unsafe { (api.def_window_proc)(hwnd, msg, wparam, lparam) }
        }

        /// Hidden `HWND_MESSAGE` window owned by Thread 0, or 0 before the first loop.
        static WINDOW: AtomicIsize = AtomicIsize::new(0);

        pub(super) fn prepare() -> bool {
            if WINDOW.load(Ordering::Acquire) != 0 {
                return true;
            }
            let Some(api) = user32() else {
                return false;
            };
            let h_instance = unsafe { GetModuleHandleA(ptr::null()) };
            let class = WndClassA {
                lpfn_wnd_proc: Some(wnd_proc),
                h_instance,
                lpsz_class_name: CLASS_NAME.as_ptr(),
                ..WndClassA::default()
            };
            // SAFETY: `class` and its name outlive both calls.
            let hwnd = unsafe {
                // Fails harmlessly if an earlier attempt already registered the class.
                (api.register_class)(&raw const class);
                (api.create_window_ex)(
                    0,
                    CLASS_NAME.as_ptr(),
                    ptr::null(),
                    0,
                    0,
                    0,
                    0,
                    0,
                    HWND_MESSAGE,
                    0,
                    h_instance,
                    ptr::null(),
                )
            };
            WINDOW.store(hwnd, Ordering::Release);
            hwnd != 0
        }

        pub(super) fn post() -> bool {
            let hwnd = WINDOW.load(Ordering::Acquire);
            hwnd != 0
                && user32().is_some_and(|api| unsafe {
                    (api.post_message)(hwnd, WM_BAML_OS_THREAD_DRAIN, 0, 0) != 0
                })
        }
    }

    /// Other targets have no such queue, so loops there rely on their custom wake.
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    mod os_queue {
        pub(super) fn prepare() -> bool {
            true
        }

        /// Reports success so that the request stays marked as queued and is not repeated.
        pub(super) fn post() -> bool {
            true
        }
    }

    /// Handles one drain request from [`os_queue`].
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    fn drain_main_thread() {
        if let Some(main) = MAIN_THREAD.get() {
            main.inner.lock().os_drain_queued = false;
            main.drain_pending();
        }
    }

    struct CustomWake {
        wake_fn: Option<OsThreadCallbackFn>,
        drop_fn: Option<OsThreadDropFn>,
        data: *mut c_void,
    }

    // SAFETY: Custom wake closures are required by the public API to be `Send + Sync + 'static`.
    unsafe impl Send for CustomWake {}
    // SAFETY: Custom wake closures are required by the public API to be `Send + Sync + 'static`.
    unsafe impl Sync for CustomWake {}

    impl Drop for CustomWake {
        fn drop(&mut self) {
            if let Some(drop_fn) = self.drop_fn {
                // SAFETY: `set_active_loop_wake`'s caller gave us `data` to drop exactly once.
                unsafe { drop_fn(self.data) };
            }
        }
    }

    enum MailboxItem {
        Callback {
            run: OsThreadCallbackFn,
            drop_only: OsThreadDropFn,
            data: *mut c_void,
        },
        ResumeBamlTask {
            sched: Weak<BexScheduler>,
            task: *mut BexTask,
        },
    }

    // SAFETY: Callbacks transfer `Send` payloads and `BexTask` pointers transfer exclusive runnable ownership.
    unsafe impl Send for MailboxItem {}

    impl MailboxItem {
        fn execute(self) {
            match self {
                // SAFETY: `post_callback`'s caller gave us `data` to run exactly once.
                Self::Callback { run, data, .. } => unsafe { run(data) },
                Self::ResumeBamlTask { sched, task } => {
                    if let Some(sched) = sched.upgrade() {
                        let _ = catch_unwind(AssertUnwindSafe(|| sched.run_pinned_task_step(task)));
                    }
                }
            }
        }
    }

    /// The thread's `enter_loop_async` lifecycle.
    enum Loop {
        /// The thread waits on its `Condvar`.
        None,
        /// Not yet a running loop: if it is cancelled here, queued work must still drain.
        Claimed,
        Active {
            wake: Arc<CustomWake>,
            /// Coalesces `wake` calls; cleared by `drain_pending`.
            wake_sent: bool,
        },
    }

    struct MailboxState {
        queue: VecDeque<MailboxItem>,
        event_loop: Loop,
        /// Coalesces `os_queue` requests. Cleared ONLY when the OS queue delivers one, so loops
        /// that drain through their custom wake never accumulate unbounded OS queue entries.
        os_drain_queued: bool,
        /// Queued items still run, but nothing new is accepted.
        shutdown_requested: bool,
    }

    impl Drop for MailboxState {
        fn drop(&mut self) {
            for item in self.queue.drain(..) {
                if let MailboxItem::Callback {
                    drop_only, data, ..
                } = item
                {
                    // SAFETY: The item was never executed, so `data` is still ours to drop.
                    unsafe { drop_only(data) };
                }
            }
        }
    }

    /// Wakeups reserved under the mailbox lock, to send once it is released.
    #[derive(Default)]
    struct Wakeup {
        custom: Option<Arc<CustomWake>>,
        os_queue: bool,
    }

    struct OsThreadInner {
        thread_id: OnceLock<ThreadId>,
        is_main: bool,
        state: Mutex<MailboxState>,
        cv: Condvar,
    }

    /// User-facing refcounted handle to a dedicated OS thread.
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
                self.request_shutdown();
            }
        }
    }

    impl OsThreadInner {
        fn new(is_main: bool) -> Arc<Self> {
            Arc::new(Self {
                thread_id: OnceLock::new(),
                is_main,
                state: Mutex::new(MailboxState {
                    queue: VecDeque::new(),
                    event_loop: Loop::None,
                    os_drain_queued: false,
                    shutdown_requested: false,
                }),
                cv: Condvar::new(),
            })
        }

        fn lock(&self) -> MutexGuard<'_, MailboxState> {
            self.state.lock().unwrap()
        }

        fn is_current(&self) -> bool {
            self.thread_id.get() == Some(&thread::current().id())
        }

        /// Reserves coalesced wakeups under the mailbox lock so a delayed wake from a
        /// previous loop can never suppress the current loop's wakeup.
        fn reserve_wakeup(&self, state: &mut MailboxState) -> Wakeup {
            let Loop::Active { wake, wake_sent } = &mut state.event_loop else {
                self.cv.notify_one();
                return Wakeup::default();
            };
            Wakeup {
                custom: (!mem::replace(wake_sent, true)).then(|| Arc::clone(wake)),
                os_queue: self.is_main && !mem::replace(&mut state.os_drain_queued, true),
            }
        }

        /// Must be called without the mailbox lock: a custom wake may drain inline.
        fn send_wakeup(&self, wakeup: Wakeup) {
            if wakeup.os_queue && !os_queue::post() {
                self.lock().os_drain_queued = false;
            }
            if let Some(wake) = wakeup.custom
                && let Some(wake_fn) = wake.wake_fn
            {
                // SAFETY: `wake` keeps `data` alive, and `wake_fn` may run on any thread.
                unsafe { wake_fn(wake.data) };
            }
        }

        /// Main idle mailbox loop for OS Thread 0 and spawned `OsThread`s.
        ///
        /// Sleeps on `Condvar` at 0% CPU when empty; drains remaining items before returning
        /// once `shutdown_requested` is set.
        fn pump_until_shutdown(&self) {
            assert!(
                self.is_current(),
                "OsThread::pump_until_shutdown must be called on its owning OS thread"
            );
            let mut state = self.lock();
            loop {
                if let Some(item) = state.queue.pop_front() {
                    drop(state);
                    item.execute();
                    state = self.lock();
                } else if state.shutdown_requested {
                    return;
                } else {
                    state = self.cv.wait(state).unwrap();
                }
            }
        }
    }

    impl OsThreadHandle {
        #[inline]
        pub fn is_current(&self) -> bool {
            self.inner.is_current()
        }

        /// Runs this thread's mailbox until shutdown is requested and the queue is empty.
        pub fn pump_until_shutdown(&self) {
            self.inner.pump_until_shutdown();
        }

        /// Stops accepting new items and lets this thread's idle loop exit once the items
        /// already queued have run.
        ///
        /// The refusal has no exceptions, so a callback that keeps reposting itself cannot hold
        /// up the exit. `Pinned<T>` does not need one: a value dropped on its own thread is
        /// destroyed inline, and a `Pinned<T>` on a spawned thread holds a handle, which delays
        /// shutdown until after its destroy job is queued.
        ///
        /// Atomically returns `true` if this thread currently has a live running event loop
        /// under the mailbox lock, closing any TOCTOU race with concurrent `claim_loop()` /
        /// `set_active_loop_wake()` calls.
        pub fn request_shutdown(&self) -> bool {
            let mut state = self.inner.lock();
            state.shutdown_requested = true;
            self.inner.cv.notify_one();
            matches!(state.event_loop, Loop::Active { .. })
        }

        /// Posts a type-erased C-ABI callback onto this thread's FIFO mailbox.
        ///
        /// Returns `true` if enqueued (ownership of `data` transferred to the mailbox),
        /// or `false` if shutdown was requested (caller retains ownership of `data`).
        ///
        /// # Safety
        /// `data` must be valid to pass once to either `run` (on the owning OS thread) or
        /// `drop_only` (on teardown), and must be safe to send across threads.
        pub unsafe fn post_callback(
            &self,
            run: OsThreadCallbackFn,
            drop_only: OsThreadDropFn,
            data: *mut c_void,
        ) -> bool {
            self.enqueue(MailboxItem::Callback {
                run,
                drop_only,
                data,
            })
        }

        /// Enqueues a pinned BAML task onto this thread's FIFO mailbox.
        ///
        /// # Safety
        /// `task` must be a live, exclusively owned runnable `BexTask` belonging to `sched`.
        pub unsafe fn enqueue_baml_task(
            &self,
            sched: Weak<BexScheduler>,
            task: *mut BexTask,
        ) -> bool {
            self.enqueue(MailboxItem::ResumeBamlTask { sched, task })
        }

        fn enqueue(&self, item: MailboxItem) -> bool {
            // Once `item` is queued, running it may free `self`.
            let inner = Arc::clone(&self.inner);
            let wakeup = {
                let mut state = inner.lock();
                if state.shutdown_requested {
                    return false;
                }
                state.queue.push_back(item);
                inner.reserve_wakeup(&mut state)
            };
            inner.send_wakeup(wakeup);
            true
        }

        pub fn claim_loop(&self) -> u8 {
            let mut state = self.inner.lock();
            if state.shutdown_requested {
                return CLAIM_LOOP_SHUT_DOWN;
            }
            if !matches!(state.event_loop, Loop::None) {
                return CLAIM_LOOP_ALREADY_IN_LOOP;
            }
            state.event_loop = Loop::Claimed;
            CLAIM_LOOP_OK
        }

        /// Activates the claimed loop, enabling OS main-queue pumping (on macOS/Windows main
        /// thread) and the optional custom `wake_fn`, and triggers an immediate wakeup if items
        /// were already queued while `setup` ran.
        ///
        /// Returns `false` if shutdown was requested before entering the loop, or if the main
        /// thread's OS queue cannot deliver wakeups. `data` is then dropped and the caller must
        /// skip `run_loop`.
        ///
        /// # Safety
        /// `data` must be valid to pass to `wake_fn` (concurrently from any thread) and
        /// consumed exactly once by `drop_fn`.
        pub unsafe fn set_active_loop_wake(
            &self,
            wake_fn: Option<OsThreadCallbackFn>,
            drop_fn: Option<OsThreadDropFn>,
            data: *mut c_void,
        ) -> bool {
            // Declared before `state`, so a refused `wake` drops outside the mailbox lock.
            let wake = Arc::new(CustomWake {
                wake_fn,
                drop_fn,
                data,
            });
            if self.inner.is_main && !(self.is_current() && os_queue::prepare()) {
                return false;
            }
            let mut state = self.inner.lock();
            if state.shutdown_requested {
                return false;
            }
            let active = Loop::Active {
                wake,
                wake_sent: false,
            };
            let previous = mem::replace(&mut state.event_loop, active);
            let wakeup = if state.queue.is_empty() {
                Wakeup::default()
            } else {
                self.inner.reserve_wakeup(&mut state)
            };
            drop(state);
            drop(previous);
            self.inner.send_wakeup(wakeup);
            true
        }

        /// Returns this `OsThread` from its event loop, or an unused claim, to its idle loop.
        pub fn finish_loop(&self) {
            let previous = mem::replace(&mut self.inner.lock().event_loop, Loop::None);
            self.inner.cv.notify_one();
            // The mailbox lock is released: dropping a custom wake runs foreign code.
            drop(previous);
        }

        /// Drains up to one queue-snapshot worth of callbacks and ready BAML task slices
        /// on this `OsThread`.
        ///
        /// Bounded per call so yielding pinned tasks cannot starve native OS event loops;
        /// if items remain after the budget is exhausted, re-arms a loop wake and returns.
        /// Safe to invoke re-entrantly (e.g. from nested modal Cocoa run loops like `NSOpenPanel`).
        pub fn drain_pending(&self) {
            if !self.is_current() {
                return;
            }
            // Never register a nested `OSWorker` on top of an already-`SAFEPOINT_RUNNING`
            // `OSWorker` on the same OS thread (which would self-deadlock STW GC). Leave BAML
            // tasks queued until the outer step detaches, but still run callbacks.
            let defer_baml = current_thread_has_running_pinned_mutator();
            let deferred = |item: &MailboxItem| {
                defer_baml && matches!(item, MailboxItem::ResumeBamlTask { .. })
            };
            let mut budget = {
                let mut state = self.inner.lock();
                // Clear BEFORE running items so any concurrent push re-arms a wake, and so
                // nested modal loops triggered inside an item receive fresh wakes.
                if let Loop::Active { wake_sent, .. } = &mut state.event_loop {
                    *wake_sent = false;
                }
                state.queue.len()
            };
            let mut skipped = 0;
            while skipped < budget {
                let item = {
                    let mut state = self.inner.lock();
                    if state.queue.get(skipped).is_some_and(deferred) {
                        skipped += 1;
                        continue;
                    }
                    state.queue.remove(skipped)
                };
                let Some(item) = item else {
                    break;
                };
                budget -= 1;
                item.execute();
            }

            // Do not re-arm for deferred tasks alone: a custom wake that drains inline would
            // recurse until stack overflow. The outer `drain_pending` (or `pump_until_shutdown`)
            // runs them once the pinned mutator detaches.
            let wakeup = {
                let mut state = self.inner.lock();
                if state.queue.iter().all(deferred) {
                    return;
                }
                self.inner.reserve_wakeup(&mut state)
            };
            self.inner.send_wakeup(wakeup);
        }
    }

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
    #[inline]
    pub fn main_thread() -> Option<Arc<OsThreadHandle>> {
        MAIN_THREAD.get().map(Arc::clone)
    }

    pub(super) fn spawn(
        name: Option<&str>,
        stack_size: Option<usize>,
    ) -> std::io::Result<Arc<OsThreadHandle>> {
        let inner = OsThreadInner::new(false);
        let inner_bg = Arc::clone(&inner);
        let mut builder = thread::Builder::new();
        if let Some(name) = name {
            builder = builder.name(name.to_owned());
        }
        if let Some(size) = stack_size {
            builder = builder.stack_size(size);
        }
        let thread = builder.spawn(move || {
            #[cfg(unix)]
            let _alt_stack = install_thread_alt_stack();
            let _ = inner_bg.thread_id.set(thread::current().id());
            inner_bg.pump_until_shutdown();
        })?;
        // Both sides set the ID, so `is_current()` is right from the first use on either thread.
        let _ = inner.thread_id.set(thread.thread().id());
        Ok(Arc::new(OsThreadHandle { inner }))
    }
}
