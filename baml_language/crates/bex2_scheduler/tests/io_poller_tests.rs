//! Tests of who polls for I/O, with a mock poller. It is process-wide, so every test needs
//! a process of its own, as `cargo nextest` gives it.

#![cfg(all(
    not(stackless),
    any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))
))]
#![allow(unsafe_code, clippy::items_after_statements)]

use std::{
    ffi::c_void,
    ptr,
    sync::{
        Arc, Mutex, Once, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use bex2_abi::{OSWorker, Runtime};
use bex2_heap::StackMaps;
use bex2_heap_types::{RustInstanceData, Value, user_payload_vtable};
use bex2_scheduler::{
    BexTask, IoPollerOps, IoWakeCallbackFn, NATIVE_ASYNC_DONE, NATIVE_ASYNC_WAIT, NativeAsyncOps,
    Scheduler,
    os_thread::{OsThreadHandle, spawn_os_thread},
    register_io_poller_raw, register_native_async_ops,
};
use bex2_scheduler_test_support::{
    RustRootTask, RustTaskTrampolineFn, alloc_rust_task_closure, task_async_await,
    task_await_future, task_collect_garbage, task_spawn_simple, task_yield,
};

/// Long enough for idle workers and the preemption monitor to go to sleep.
const UNTIL_ASLEEP: Duration = Duration::from_millis(100);

static THREAD: OnceLock<Arc<OsThreadHandle>> = OnceLock::new();
/// The task that waits for I/O, and its generation.
static WAITER: Mutex<Option<(usize, u32)>> = Mutex::new(None);
static IS_READY: AtomicBool = AtomicBool::new(false);
static IS_KICKED: AtomicBool = AtomicBool::new(false);
/// Runs in a poll that does not block, after it woke a task.
static AFTER_WAKE: OnceLock<fn()> = OnceLock::new();

/// The I/O of this poller is always ready.
unsafe fn wake_waiter(wake: IoWakeCallbackFn, ctx: *mut c_void) -> usize {
    let Some((task, generation)) = WAITER.lock().unwrap().take() else {
        return 0;
    };
    IS_READY.store(true, Ordering::SeqCst);
    // As `wake_task_from_io` does: the task may not have parked yet.
    unsafe { (*(task as *const BexTask)).io_notified.set() };
    unsafe { wake(ctx, task as *mut u8, generation, ptr::null()) };
    1
}
unsafe extern "C" fn poll_nonblocking(
    _state: *mut c_void,
    wake: IoWakeCallbackFn,
    ctx: *mut c_void,
) -> usize {
    let woken = unsafe { wake_waiter(wake, ctx) };
    if let Some(after_wake) = AFTER_WAKE.get().filter(|_| woken != 0) {
        after_wake();
    }
    woken
}
unsafe extern "C" fn poll_blocking(
    _state: *mut c_void,
    _waker: *mut c_void,
    timeout_ns: u64,
    wake: IoWakeCallbackFn,
    ctx: *mut c_void,
) -> usize {
    let start = Instant::now();
    while !IS_KICKED.swap(false, Ordering::SeqCst)
        && start.elapsed() < Duration::from_nanos(timeout_ns)
    {
        if unsafe { wake_waiter(wake, ctx) } != 0 {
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

/// Like real I/O, the first one registers the poller.
unsafe extern "C" fn start_io(worker: *mut OSWorker, _op: *mut c_void, _out: *mut Value) -> u64 {
    static REGISTER: Once = Once::new();
    if IS_READY.swap(false, Ordering::SeqCst) {
        return NATIVE_ASYNC_DONE;
    }
    assert!(THREAD.get().unwrap().is_current());
    REGISTER.call_once(|| {
        assert!(unsafe { register_io_poller_raw(&raw const POLLER, ptr::null_mut()) });
    });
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

unsafe fn await_io(worker: *mut OSWorker) -> *mut OSWorker {
    unsafe { task_async_await(worker, ptr::dangling_mut::<u8>().cast(), false) }.0
}

/// Moves the current task to `THREAD`.
unsafe fn move_to_os_thread(worker: *mut OSWorker) -> *mut OSWorker {
    let task = unsafe { (&*worker).ext.current_task }.cast::<BexTask>();
    unsafe { (*task).os_thread = THREAD.get().cloned() };
    unsafe { task_yield(worker) }
}

/// Waits in native code, so that a garbage collection need not wait for this task.
unsafe fn wait_for(worker: *mut OSWorker, flag: &AtomicBool) {
    unsafe { &mut *worker }.in_native(|| {
        while !flag.load(Ordering::SeqCst) {
            thread::sleep(Duration::from_millis(1));
        }
    });
}

unsafe fn wait_until_asleep(worker: *mut OSWorker) {
    unsafe { &mut *worker }.in_native(|| thread::sleep(UNTIL_ASLEEP));
}

/// Runs `root` on a scheduler with `workers` workers. Fails if it takes too long.
fn run(workers: usize, root: RustTaskTrampolineFn) {
    let os_thread = spawn_os_thread(Some("sched-io-test"), None).expect("spawn os thread");
    assert!(THREAD.set(os_thread).is_ok(), "one test per process");
    unsafe { register_native_async_ops(&raw const OPS) };
    let (finished, is_finished) = std::sync::mpsc::channel();
    thread::spawn(move || {
        let rt = Runtime::new(0, StackMaps::empty(), ptr::null());
        let mut worker = OSWorker::new(Arc::clone(&rt));
        let sched = Scheduler::with_worker_count(rt, workers);
        unsafe { sched.run_rust_root_task(&mut worker, root, ptr::null(), 0) };
        sched.detach();
        finished.send(()).unwrap();
    });
    is_finished
        .recv_timeout(Duration::from_secs(10))
        .expect("nobody waited for the I/O");
}

/// The first I/O of a process may start on an `OsThread`, once every worker is idle and
/// the preemption monitor sleeps. A worker must still wait for it.
#[test]
fn first_io_on_an_os_thread_finishes_while_workers_are_idle() {
    unsafe extern "C" fn pinned(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        _out: *mut Value,
    ) -> *mut OSWorker {
        worker = unsafe { move_to_os_thread(worker) };
        unsafe { wait_until_asleep(worker) };
        unsafe { await_io(worker) }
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
    run(2, root);
}

/// The only worker goes idle while the preemption monitor polls, so it cannot be the
/// poller itself. The monitor must send it there before going to sleep, or the next I/O,
/// started on an `OsThread`, would go unnoticed.
#[test]
fn monitor_hands_the_poller_over_to_a_worker_that_went_idle() {
    static IS_ON_THREAD: AtomicBool = AtomicBool::new(false);
    static IS_WORKER_BUSY: AtomicBool = AtomicBool::new(false);
    static IS_MONITOR_POLLING: AtomicBool = AtomicBool::new(false);
    static IS_POLL_OVER: AtomicBool = AtomicBool::new(false);

    unsafe extern "C" fn pinned(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        _out: *mut Value,
    ) -> *mut OSWorker {
        worker = unsafe { move_to_os_thread(worker) };
        IS_ON_THREAD.store(true, Ordering::SeqCst);
        unsafe { wait_for(worker, &IS_WORKER_BUSY) };
        worker = unsafe { await_io(worker) };
        unsafe { wait_for(worker, &IS_POLL_OVER) };
        unsafe { wait_until_asleep(worker) };
        unsafe { await_io(worker) }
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
        let future = unsafe { &mut *worker }.push_root(future);
        while !IS_ON_THREAD.load(Ordering::SeqCst) {
            worker = unsafe { task_yield(worker) };
        }
        IS_WORKER_BUSY.store(true, Ordering::SeqCst);
        unsafe { wait_for(worker, &IS_MONITOR_POLLING) };
        let future = unsafe { &*worker }.get_root(future);
        unsafe { task_await_future(worker, future, false) }.0
    }

    let hold_poll = || {
        IS_MONITOR_POLLING.store(true, Ordering::SeqCst);
        thread::sleep(UNTIL_ASLEEP);
        IS_POLL_OVER.store(true, Ordering::SeqCst);
    };
    assert!(AFTER_WAKE.set(hold_poll).is_ok());
    run(1, root);
}

static IS_IN_DROP: AtomicBool = AtomicBool::new(false);
static IS_IO_DONE: AtomicBool = AtomicBool::new(false);
static WAS_IO_DONE_IN_DROP: AtomicBool = AtomicBool::new(false);

/// A user struct whose `Drop` waits for the I/O of [`io_during_drop`].
struct WaitsForIo;
impl Drop for WaitsForIo {
    fn drop(&mut self) {
        IS_IN_DROP.store(true, Ordering::SeqCst);
        let start = Instant::now();
        while !IS_IO_DONE.load(Ordering::SeqCst) && start.elapsed() < Duration::from_secs(5) {
            thread::sleep(Duration::from_millis(1));
        }
        WAS_IO_DONE_IN_DROP.store(IS_IO_DONE.load(Ordering::SeqCst), Ordering::SeqCst);
    }
}

unsafe extern "C" fn io_during_drop(
    mut worker: *mut OSWorker,
    _args: *const Value,
    _argc: usize,
    _out: *mut Value,
) -> *mut OSWorker {
    worker = unsafe { move_to_os_thread(worker) };
    unsafe { wait_for(worker, &IS_IN_DROP) };
    unsafe { wait_until_asleep(worker) };
    worker = unsafe { await_io(worker) };
    IS_IO_DONE.store(true, Ordering::SeqCst);
    worker
}

/// Runs [`io_during_drop`] while the only worker is in the `Drop` of a [`WaitsForIo`].
unsafe fn drop_during_io(
    mut worker: *mut OSWorker,
    collect: unsafe fn(*mut OSWorker) -> *mut OSWorker,
) -> *mut OSWorker {
    let closure = alloc_rust_task_closure(unsafe { &mut *worker }, io_during_drop, &[]);
    let future;
    (worker, future) = unsafe { task_spawn_simple(worker, closure) };
    let future = unsafe { &mut *worker }.push_root(future);
    // It moves to its thread.
    worker = unsafe { task_yield(worker) };

    let class = unsafe { &*worker }.runtime().anonymous_rust_class();
    let payload = Arc::into_raw(Arc::new(WaitsForIo)).cast_mut().cast();
    unsafe {
        let payload = RustInstanceData::new(payload, Some(user_payload_vtable::<WaitsForIo>()));
        (&mut *worker).alloc_rust_instance(class, payload, &[]);
        worker = collect(worker);
    }

    let future = unsafe { &*worker }.get_root(future);
    unsafe { task_await_future(worker, future, false) }.0
}

/// User `Drop` code runs after a turn of a task, for as long as it likes.
#[test]
fn io_finishes_while_the_only_worker_runs_a_slow_drop() {
    unsafe extern "C" fn root(
        worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        _out: *mut Value,
    ) -> *mut OSWorker {
        unsafe {
            drop_during_io(worker, |worker| {
                (&mut *worker).collect_major(0);
                task_yield(worker)
            })
        }
    }
    run(1, root);
    assert!(WAS_IO_DONE_IN_DROP.load(Ordering::SeqCst));
}

/// The same for a `Drop` that `baml.sys.collect_garbage()` runs.
#[test]
fn io_finishes_while_collect_garbage_runs_a_slow_drop() {
    unsafe extern "C" fn root(
        worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        _out: *mut Value,
    ) -> *mut OSWorker {
        unsafe { drop_during_io(worker, |worker| task_collect_garbage(worker, false)) }
    }
    run(1, root);
    assert!(WAS_IO_DONE_IN_DROP.load(Ordering::SeqCst));
}
