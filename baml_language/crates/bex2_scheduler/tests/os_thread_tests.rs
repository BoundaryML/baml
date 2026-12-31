//! Scheduler-level unit & stress tests for `OsThreadHandle`.

#![cfg(not(stackless))]
#![allow(unsafe_code, clippy::items_after_statements)]

use std::{
    ffi::c_void,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use bex2_heap::Mutator;
use bex2_scheduler::os_thread::{OsThreadHandle, spawn_os_thread};

fn post_closure<F: FnOnce() + Send + 'static>(handle: &OsThreadHandle, f: F) -> bool {
    unsafe extern "C" fn run<F: FnOnce() + Send + 'static>(data: *mut c_void) {
        let f = unsafe { Box::from_raw(data.cast::<F>()) };
        f();
    }
    unsafe extern "C" fn drop_only<F: Send + 'static>(data: *mut c_void) {
        drop(unsafe { Box::from_raw(data.cast::<F>()) });
    }
    let data = Box::into_raw(Box::new(f)).cast::<c_void>();
    unsafe { handle.post_callback(run::<F>, drop_only::<F>, data) }
}

#[test]
fn os_thread_fifo_ordering_and_clean_drain_on_drop() {
    let t = spawn_os_thread(Some("sched-test-fifo"), None).expect("spawn os thread");
    assert!(!t.is_current());

    let seen = Arc::new(Mutex::new(Vec::<usize>::new()));
    let done = Arc::new((Mutex::new(false), Condvar::new()));

    for i in 0..64usize {
        let seen_c = Arc::clone(&seen);
        let t_c = Arc::clone(&t);
        let done_c = Arc::clone(&done);
        assert!(post_closure(&t, move || {
            assert!(t_c.is_current());
            seen_c.lock().unwrap().push(i);
            if i == 63 {
                let (lk, cv) = &*done_c;
                *lk.lock().unwrap() = true;
                cv.notify_one();
            }
        }));
    }

    drop(t);

    let (lk, cv) = &*done;
    let mut g = lk.lock().unwrap();
    while !*g {
        let (ng, res) = cv.wait_timeout(g, Duration::from_secs(5)).unwrap();
        assert!(
            !res.timed_out(),
            "OsThread did not drain queued items on drop"
        );
        g = ng;
    }

    let expected: Vec<usize> = (0..64).collect();
    assert_eq!(*seen.lock().unwrap(), expected);
}

#[test]
fn os_thread_reentrant_drain_pending_executes_nested_callbacks() {
    let t = spawn_os_thread(Some("sched-test-reentrant"), None).expect("spawn os thread");
    let order = Arc::new(Mutex::new(Vec::<&'static str>::new()));
    let done = Arc::new((Mutex::new(false), Condvar::new()));

    let order_c = Arc::clone(&order);
    let done_c = Arc::clone(&done);
    let t_c = Arc::clone(&t);

    assert!(post_closure(&t, move || {
        order_c.lock().unwrap().push("outer:start");
        let order_inner = Arc::clone(&order_c);
        assert!(post_closure(&t_c, move || {
            order_inner.lock().unwrap().push("nested:ran");
        }));
        t_c.drain_pending();
        order_c.lock().unwrap().push("outer:end");
        let (lk, cv) = &*done_c;
        *lk.lock().unwrap() = true;
        cv.notify_one();
    }));

    let (lk, cv) = &*done;
    let mut g = lk.lock().unwrap();
    while !*g {
        let (ng, res) = cv.wait_timeout(g, Duration::from_secs(5)).unwrap();
        assert!(!res.timed_out(), "re-entrant drain_pending hung");
        g = ng;
    }

    assert_eq!(
        *order.lock().unwrap(),
        vec!["outer:start", "nested:ran", "outer:end"]
    );
}

#[test]
fn stw_safepoint_never_stalls_on_idle_busy_or_loop_os_thread() {
    let t = spawn_os_thread(Some("sched-test-stw"), None).expect("spawn os thread");
    let mut mutator = Mutator::standalone(1024 * 1024);
    let coord = Arc::clone(mutator.safepoint());

    for _ in 0..5 {
        coord.with_stop_the_world(&mut mutator, |_| {});
    }

    let entered = Arc::new((Mutex::new(false), Condvar::new()));
    let release = Arc::new((Mutex::new(false), Condvar::new()));
    let entered_bg = Arc::clone(&entered);
    let release_bg = Arc::clone(&release);
    assert!(post_closure(&t, move || {
        {
            let (lk, cv) = &*entered_bg;
            *lk.lock().unwrap() = true;
            cv.notify_one();
        }
        let (lk, cv) = &*release_bg;
        let mut g = lk.lock().unwrap();
        while !*g {
            g = cv.wait(g).unwrap();
        }
    }));

    {
        let (lk, cv) = &*entered;
        let mut g = lk.lock().unwrap();
        while !*g {
            g = cv.wait(g).unwrap();
        }
    }

    let stw_count = Arc::new(AtomicUsize::new(0));
    for _ in 0..10 {
        let c = Arc::clone(&stw_count);
        coord.with_stop_the_world(&mut mutator, |_| {
            c.fetch_add(1, Ordering::Relaxed);
        });
    }
    assert_eq!(stw_count.load(Ordering::Relaxed), 10);

    {
        let (lk, cv) = &*release;
        *lk.lock().unwrap() = true;
        cv.notify_one();
    }

    assert_eq!(t.claim_loop(), 0);
    assert_eq!(t.claim_loop(), 1);
    let woken = Arc::new(AtomicBool::new(false));
    let woken_bg = Arc::clone(&woken);
    unsafe extern "C" fn wake_fn(data: *mut c_void) {
        let flag = unsafe { &*data.cast::<AtomicBool>() };
        flag.store(true, Ordering::Release);
    }
    unsafe extern "C" fn drop_wake(data: *mut c_void) {
        drop(unsafe { Arc::from_raw(data.cast::<AtomicBool>()) });
    }
    assert!(unsafe {
        t.set_active_loop_wake(
            Some(wake_fn),
            Some(drop_wake),
            Arc::into_raw(woken_bg).cast_mut().cast(),
        )
    });

    let ran_in_loop = Arc::new(AtomicBool::new(false));
    let ran_bg = Arc::clone(&ran_in_loop);
    assert!(post_closure(&t, move || {
        ran_bg.store(true, Ordering::Release);
    }));
    assert!(woken.load(Ordering::Acquire));

    coord.with_stop_the_world(&mut mutator, |_| {});

    t.finish_loop();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !ran_in_loop.load(Ordering::Acquire) {
        assert!(
            std::time::Instant::now() < deadline,
            "callback did not drain after finish_loop"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn drain_pending_is_bounded_and_claim_loop_rejects_after_shutdown() {
    let t = spawn_os_thread(Some("sched-bounded-drain"), None).expect("spawn os thread");
    assert_eq!(t.claim_loop(), 0);
    let wake_count = Arc::new(AtomicUsize::new(0));
    let wake_bg = Arc::clone(&wake_count);
    unsafe extern "C" fn wake_fn(data: *mut c_void) {
        let counter = unsafe { &*data.cast::<AtomicUsize>() };
        counter.fetch_add(1, Ordering::AcqRel);
    }
    unsafe extern "C" fn drop_wake(data: *mut c_void) {
        drop(unsafe { Arc::from_raw(data.cast::<AtomicUsize>()) });
    }

    let executed = Arc::new(AtomicUsize::new(0));
    let executed_bg = Arc::clone(&executed);
    let done = Arc::new((Mutex::new(false), Condvar::new()));
    let done_bg = Arc::clone(&done);
    let t_inner = Arc::clone(&t);
    let t_repost = Arc::clone(&t);

    assert!(post_closure(&t, move || {
        assert!(unsafe {
            t_inner.set_active_loop_wake(
                Some(wake_fn),
                Some(drop_wake),
                Arc::into_raw(wake_bg).cast_mut().cast(),
            )
        });
        let executed_inner = Arc::clone(&executed_bg);
        let t_repost_inner = Arc::clone(&t_repost);
        assert!(post_closure(&t_repost, move || {
            let n = executed_inner.fetch_add(1, Ordering::AcqRel);
            if n == 0 {
                let executed_second = Arc::clone(&executed_inner);
                assert!(post_closure(&t_repost_inner, move || {
                    executed_second.fetch_add(1, Ordering::AcqRel);
                }));
            }
        }));
        t_inner.drain_pending();
        assert_eq!(executed_bg.load(Ordering::Acquire), 1);
        t_inner.drain_pending();
        assert_eq!(executed_bg.load(Ordering::Acquire), 2);

        assert!(t_inner.request_shutdown());
        t_inner.finish_loop();
        assert_eq!(t_inner.claim_loop(), 2);

        let (lk, cv) = &*done_bg;
        *lk.lock().unwrap() = true;
        cv.notify_one();
    }));

    let (lk, cv) = &*done;
    let mut g = lk.lock().unwrap();
    while !*g {
        let (ng, res) = cv.wait_timeout(g, Duration::from_secs(5)).unwrap();
        assert!(!res.timed_out(), "bounded drain / shutdown test timed out");
        g = ng;
    }
    assert!(wake_count.load(Ordering::Acquire) >= 1);
}

#[test]
#[should_panic(expected = "owning OS thread")]
fn pump_until_shutdown_panics_from_wrong_thread() {
    let t = spawn_os_thread(Some("sched-wrong-pump"), None).expect("spawn os thread");
    t.pump_until_shutdown();
}

#[test]
fn claimed_but_unstarted_loop_shutdown_returns_false_and_rejects_activation() {
    let t = spawn_os_thread(Some("sched-unstarted-loop"), None).expect("spawn os thread");
    assert_eq!(t.claim_loop(), 0);
    assert!(
        !t.request_shutdown(),
        "request_shutdown must return false when loop was claimed but never entered"
    );

    let dropped = Arc::new(AtomicBool::new(false));
    let dropped_bg = Arc::clone(&dropped);
    unsafe extern "C" fn wake_fn(_data: *mut c_void) {}
    unsafe extern "C" fn drop_wake(data: *mut c_void) {
        let flag = unsafe { Arc::from_raw(data.cast::<AtomicBool>()) };
        flag.store(true, Ordering::Release);
    }
    let activated = unsafe {
        t.set_active_loop_wake(
            Some(wake_fn),
            Some(drop_wake),
            Arc::into_raw(dropped_bg).cast_mut().cast(),
        )
    };
    assert!(
        !activated,
        "set_active_loop_wake must fail after request_shutdown"
    );
    assert!(
        dropped.load(Ordering::Acquire),
        "rejected custom wake callback must be dropped cleanly"
    );
    t.finish_loop();
}

/// A callback that reposts itself must not keep its thread alive after shutdown, and
/// everything accepted before the request must still run in order.
#[test]
fn self_reposting_callback_does_not_block_shutdown() {
    struct Repost {
        thread: Arc<OsThreadHandle>,
        refused: std::sync::mpsc::Sender<()>,
    }
    unsafe extern "C" fn run(data: *mut c_void) {
        let state = unsafe { &*data.cast::<Repost>() };
        if !unsafe { state.thread.post_callback(run, drop_only, data) } {
            // Refused: the caller still owns `data`.
            let state = unsafe { Box::from_raw(data.cast::<Repost>()) };
            let _ = state.refused.send(());
        }
    }
    unsafe extern "C" fn drop_only(data: *mut c_void) {
        drop(unsafe { Box::from_raw(data.cast::<Repost>()) });
    }

    let t = spawn_os_thread(Some("sched-self-repost"), None).expect("spawn os thread");
    let (refused, was_refused) = std::sync::mpsc::channel();
    let data = Box::into_raw(Box::new(Repost {
        thread: Arc::clone(&t),
        refused,
    }));
    assert!(unsafe { t.post_callback(run, drop_only, data.cast()) });

    let seen = Arc::new(Mutex::new(Vec::new()));
    // Hold the thread so that both items are still queued when shutdown is requested.
    let (release, hold) = std::sync::mpsc::channel::<()>();
    assert!(post_closure(&t, move || {
        let _ = hold.recv();
    }));
    for i in 0..2 {
        let seen = Arc::clone(&seen);
        assert!(post_closure(&t, move || seen.lock().unwrap().push(i)));
    }
    t.request_shutdown();
    assert!(
        !post_closure(&t, || {}),
        "a post after shutdown was requested must be refused"
    );
    release.send(()).unwrap();

    was_refused
        .recv_timeout(Duration::from_secs(10))
        .expect("the reposting callback kept running after shutdown was requested");
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while seen.lock().unwrap().len() < 2 {
        assert!(
            std::time::Instant::now() < deadline,
            "items accepted before shutdown did not run"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(*seen.lock().unwrap(), vec![0, 1]);
}

/// While a pinned BAML task runs, a nested `drain_pending` must run queued callbacks but leave
/// other pinned tasks queued, because their step would register a second mutator on this thread
/// and deadlock stop-the-world GC. Tasks left behind must not ask for another wake either.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn nested_drain_defers_pinned_tasks_but_runs_callbacks() {
    use bex2_abi::{OSWorker, Runtime};
    use bex2_heap::StackMaps;
    use bex2_heap_types::Value;
    use bex2_scheduler::Scheduler;
    use bex2_scheduler_test_support::{
        RustRootTask, alloc_rust_task_closure, task_await_future, task_spawn_simple, task_yield,
    };

    static THREAD: std::sync::OnceLock<Arc<OsThreadHandle>> = std::sync::OnceLock::new();
    static WAKES: AtomicUsize = AtomicUsize::new(0);
    static LOOP_READY: AtomicBool = AtomicBool::new(false);
    static CALLBACK_RAN: AtomicBool = AtomicBool::new(false);
    static SECOND_RAN: AtomicBool = AtomicBool::new(false);

    fn wait_for(what: &str, ready: impl Fn() -> bool) {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !ready() {
            assert!(std::time::Instant::now() < deadline, "timed out: {what}");
            std::thread::yield_now();
        }
    }
    /// Pins the current task to `THREAD` and moves there.
    unsafe fn move_to_thread(worker: *mut OSWorker) -> *mut OSWorker {
        let task = unsafe { (&*worker).ext.current_task }.cast::<bex2_scheduler::BexTask>();
        unsafe { (*task).os_thread = THREAD.get().cloned() };
        let worker = unsafe { task_yield(worker) };
        assert!(THREAD.get().unwrap().is_current());
        worker
    }
    unsafe extern "C" fn count_wake(_data: *mut c_void) {
        WAKES.fetch_add(1, Ordering::SeqCst);
    }
    unsafe extern "C" fn second(
        worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        _out: *mut Value,
    ) -> *mut OSWorker {
        wait_for("the loop to start", || LOOP_READY.load(Ordering::SeqCst));
        let worker = unsafe { move_to_thread(worker) };
        SECOND_RAN.store(true, Ordering::SeqCst);
        worker
    }
    unsafe extern "C" fn first(
        worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        _out: *mut Value,
    ) -> *mut OSWorker {
        let worker = unsafe { move_to_thread(worker) };
        let t = THREAD.get().unwrap();
        assert_eq!(t.claim_loop(), 0);
        assert!(unsafe { t.set_active_loop_wake(Some(count_wake), None, std::ptr::null_mut()) });
        LOOP_READY.store(true, Ordering::SeqCst);
        wait_for("the second task to be queued", || {
            WAKES.load(Ordering::SeqCst) == 1
        });
        assert!(post_closure(t, || CALLBACK_RAN.store(true, Ordering::SeqCst)));

        t.drain_pending();
        assert!(CALLBACK_RAN.load(Ordering::SeqCst));
        assert!(!SECOND_RAN.load(Ordering::SeqCst));
        assert_eq!(WAKES.load(Ordering::SeqCst), 1);
        t.finish_loop();
        worker
    }
    unsafe extern "C" fn root(
        worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        _out: *mut Value,
    ) -> *mut OSWorker {
        let mut worker = worker;
        for (slot, body) in [first as _, second as _].into_iter().enumerate() {
            let closure = alloc_rust_task_closure(unsafe { &mut *worker }, body, &[]);
            let future;
            (worker, future) = unsafe { task_spawn_simple(worker, closure) };
            unsafe { (&mut *worker).set_global(slot, future) };
        }
        for slot in 0..2 {
            let future = unsafe { (&*worker).get_global(slot) };
            (worker, _) = unsafe { task_await_future(worker, future, false) };
        }
        worker
    }

    let t = spawn_os_thread(Some("sched-nested-drain"), None).expect("spawn os thread");
    assert!(THREAD.set(t).is_ok());
    let rt = Runtime::new(2, StackMaps::empty(), std::ptr::null());
    let mut worker = OSWorker::new(Arc::clone(&rt));
    let sched = Scheduler::with_worker_count(Arc::clone(&rt), 2);
    unsafe { sched.run_rust_root_task(&mut worker, root, std::ptr::null(), 0) };
    sched.detach();
    assert!(SECOND_RAN.load(Ordering::SeqCst));
}

/// The first I/O of a process may start on an `OsThread`, once every worker is idle and
/// the preemption monitor sleeps. A worker must still wait for it.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn first_io_on_an_os_thread_finishes_while_workers_are_idle() {
    use std::{ptr, sync::OnceLock, thread, time::Instant};

    use bex2_abi::{OSWorker, Runtime};
    use bex2_heap::StackMaps;
    use bex2_heap_types::Value;
    use bex2_scheduler::{
        BexTask, IoPollerOps, IoWakeCallbackFn, NATIVE_ASYNC_DONE, NATIVE_ASYNC_WAIT,
        NativeAsyncOps, Scheduler, register_io_poller_raw, register_native_async_ops,
    };
    use bex2_scheduler_test_support::{
        RustRootTask, alloc_rust_task_closure, task_async_await, task_await_future,
        task_spawn_simple, task_yield,
    };

    static THREAD: OnceLock<Arc<OsThreadHandle>> = OnceLock::new();
    /// The task that waits for I/O, and its generation.
    static WAITER: Mutex<Option<(usize, u32)>> = Mutex::new(None);
    static IS_READY: AtomicBool = AtomicBool::new(false);
    static IS_KICKED: AtomicBool = AtomicBool::new(false);

    /// A poller whose I/O is always ready.
    unsafe extern "C" fn poll_nonblocking(
        _state: *mut c_void,
        wake: IoWakeCallbackFn,
        ctx: *mut c_void,
    ) -> usize {
        let Some((task, generation)) = WAITER.lock().unwrap().take() else {
            return 0;
        };
        IS_READY.store(true, Ordering::SeqCst);
        unsafe { wake(ctx, task as *mut u8, generation, ptr::null()) };
        1
    }
    unsafe extern "C" fn poll_blocking(
        state: *mut c_void,
        _waker: *mut c_void,
        timeout_ns: u64,
        wake: IoWakeCallbackFn,
        ctx: *mut c_void,
    ) -> usize {
        let start = Instant::now();
        while !IS_KICKED.swap(false, Ordering::SeqCst)
            && start.elapsed() < Duration::from_nanos(timeout_ns)
        {
            if unsafe { poll_nonblocking(state, wake, ctx) } != 0 {
                return 1;
            }
            thread::sleep(Duration::from_micros(200));
        }
        0
    }
    unsafe extern "C" fn waker_new(_state: *mut c_void) -> *mut c_void {
        ptr::dangling_mut::<u8>().cast()
    }
    unsafe extern "C" fn waker_free(_waker: *mut c_void) {}
    unsafe extern "C" fn kick(_waker: *mut c_void) {
        IS_KICKED.store(true, Ordering::SeqCst);
    }
    unsafe extern "C" fn has_waiters(_state: *mut c_void) -> u8 {
        u8::from(WAITER.lock().unwrap().is_some())
    }
    static POLLER: IoPollerOps = IoPollerOps {
        poll_nonblocking,
        poll_blocking,
        waker_new,
        waker_free,
        wake: kick,
        has_waiters,
    };

    unsafe extern "C" fn start_io(
        worker: *mut OSWorker,
        _op: *mut c_void,
        _out: *mut Value,
    ) -> u64 {
        if IS_READY.load(Ordering::SeqCst) {
            return NATIVE_ASYNC_DONE;
        }
        assert!(THREAD.get().unwrap().is_current());
        assert!(unsafe { register_io_poller_raw(&raw const POLLER, ptr::null_mut()) });
        let task = unsafe { (&*worker).ext.current_task }.cast::<BexTask>();
        let generation = unsafe { (*task).generation(Ordering::Acquire) };
        *WAITER.lock().unwrap() = Some((task as usize, generation));
        NATIVE_ASYNC_WAIT
    }
    unsafe extern "C" fn drop_op(_worker: *mut OSWorker, _op: *mut c_void) {}
    static OPS: NativeAsyncOps = NativeAsyncOps {
        poll: start_io,
        drop_op,
    };

    unsafe extern "C" fn pinned(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        _out: *mut Value,
    ) -> *mut OSWorker {
        let task = unsafe { (&*worker).ext.current_task }.cast::<BexTask>();
        unsafe { (*task).os_thread = THREAD.get().cloned() };
        worker = unsafe { task_yield(worker) };
        // Long enough for the workers and the monitor to go to sleep.
        thread::sleep(Duration::from_millis(100));
        unsafe { task_async_await(worker, ptr::dangling_mut::<u8>().cast(), false) }.0
    }
    unsafe extern "C" fn root(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        _out: *mut Value,
    ) -> *mut OSWorker {
        let closure = alloc_rust_task_closure(unsafe { &mut *worker }, pinned, &[]);
        let future;
        (worker, future) = unsafe { task_spawn_simple(worker, closure) };
        unsafe { task_await_future(worker, future, false) }.0
    }

    let t = spawn_os_thread(Some("sched-first-io"), None).expect("spawn os thread");
    assert!(THREAD.set(t).is_ok());
    unsafe { register_native_async_ops(&raw const OPS) };
    let (finished, is_finished) = std::sync::mpsc::channel();
    thread::spawn(move || {
        let rt = Runtime::new(0, StackMaps::empty(), ptr::null());
        let mut worker = OSWorker::new(Arc::clone(&rt));
        let sched = Scheduler::with_worker_count(rt, 2);
        unsafe { sched.run_rust_root_task(&mut worker, root, ptr::null(), 0) };
        sched.detach();
        finished.send(()).unwrap();
    });
    is_finished
        .recv_timeout(Duration::from_secs(10))
        .expect("nobody waited for the I/O");
}

/// On Windows, the main thread's mailbox is drained by messages to a hidden window. If that
/// window cannot be created, activation must fail instead of starting a loop that never wakes.
#[cfg(windows)]
#[test]
fn windows_main_loop_reports_missing_window_and_drains_through_messages() {
    use std::ffi::c_char;

    use bex2_scheduler::os_thread::init_main_thread;

    type WndProc = unsafe extern "system" fn(isize, u32, usize, isize) -> isize;

    #[repr(C)]
    #[derive(Default)]
    struct WndClassA {
        style: u32,
        wnd_proc: Option<WndProc>,
        class_extra: i32,
        window_extra: i32,
        instance: isize,
        icon: isize,
        cursor: isize,
        background: isize,
        menu_name: *const c_char,
        class_name: *const c_char,
    }
    #[repr(C)]
    #[derive(Default)]
    struct Msg {
        hwnd: isize,
        message: u32,
        wparam: usize,
        lparam: isize,
        time: u32,
        x: i32,
        y: i32,
        private: u32,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleA(name: *const c_char) -> isize;
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn RegisterClassA(class: *const WndClassA) -> u16;
        fn UnregisterClassA(name: *const c_char, instance: isize) -> i32;
        fn PeekMessageA(msg: *mut Msg, hwnd: isize, min: u32, max: u32, remove: u32) -> i32;
        fn DispatchMessageA(msg: *const Msg) -> isize;
    }
    /// Answers `WM_NCCREATE` with 0, which makes `CreateWindowExA` fail.
    unsafe extern "system" fn refuse_window(_: isize, _: u32, _: usize, _: isize) -> isize {
        0
    }
    unsafe extern "C" fn wake_fn(_data: *mut c_void) {}
    unsafe extern "C" fn drop_wake(data: *mut c_void) {
        unsafe { Arc::from_raw(data.cast::<AtomicBool>()) }.store(true, Ordering::Release);
    }

    let main = init_main_thread();
    let instance = unsafe { GetModuleHandleA(std::ptr::null()) };
    let class = WndClassA {
        wnd_proc: Some(refuse_window),
        instance,
        class_name: c"BamlOsThreadPump".as_ptr(),
        ..WndClassA::default()
    };
    assert_ne!(unsafe { RegisterClassA(&raw const class) }, 0);

    assert_eq!(main.claim_loop(), 0);
    let dropped = Arc::new(AtomicBool::new(false));
    let data = Arc::into_raw(Arc::clone(&dropped)).cast_mut().cast();
    assert!(
        !unsafe { main.set_active_loop_wake(Some(wake_fn), Some(drop_wake), data) },
        "activation must fail when the message window cannot be created"
    );
    assert!(dropped.load(Ordering::Acquire));
    main.finish_loop();

    // Once the window can be created, a loop without a custom wake is driven by its messages.
    assert_ne!(unsafe { UnregisterClassA(class.class_name, instance) }, 0);
    assert_eq!(main.claim_loop(), 0);
    assert!(unsafe { main.set_active_loop_wake(None, None, std::ptr::null_mut()) });
    let ran = Arc::new(AtomicUsize::new(0));
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    for round in 1..=2 {
        let (main_bg, ran_bg) = (Arc::clone(&main), Arc::clone(&ran));
        std::thread::spawn(move || {
            assert!(post_closure(&main_bg, move || {
                ran_bg.fetch_add(1, Ordering::AcqRel);
            }));
        })
        .join()
        .unwrap();
        while ran.load(Ordering::Acquire) < round {
            assert!(
                std::time::Instant::now() < deadline,
                "a post to the main thread did not wake its message loop"
            );
            let mut msg = Msg::default();
            const PM_REMOVE: u32 = 1;
            if unsafe { PeekMessageA(&raw mut msg, 0, 0, 0, PM_REMOVE) } != 0 {
                unsafe { DispatchMessageA(&raw const msg) };
            } else {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }
    main.finish_loop();
}

/// The callback owns the last handle, and may free it while `post_callback` still runs.
#[test]
fn a_callback_can_drop_the_last_handle() {
    struct LastHandle(*const OsThreadHandle);
    // SAFETY: the reference behind the pointer moves to the thread with it.
    unsafe impl Send for LastHandle {}
    impl Drop for LastHandle {
        fn drop(&mut self) {
            // SAFETY: this owns the reference that `into_raw` gave up.
            drop(unsafe { Arc::from_raw(self.0) });
        }
    }

    for _ in 0..200 {
        let (tx, rx) = std::sync::mpsc::channel();
        let raw = Arc::into_raw(spawn_os_thread(None, None).unwrap());
        let last = LastHandle(raw);
        // SAFETY: the handle lives until the callback runs.
        let posted = post_closure(unsafe { &*raw }, move || {
            drop(last);
            tx.send(()).unwrap();
        });
        assert!(posted);
        rx.recv_timeout(Duration::from_secs(10)).unwrap();
    }
}
