//! Unit & Gate 3 tests for `bex2_blocking`:
//! 1. Lazy zero-thread startup & idle thread reaping.
//! 2. Process-wide singleton coordination via `bex2_runtime::native_abi::baml_rt_blocking_pool_get_or_init`.
//! 3. Concurrent offload throughput + Waker wakeup.
//! 4. Pre-execution cancellation skipping queued work cleanly.
//! 5. Panic propagation without poisoning or killing pool threads.

extern crate bex2_runtime;

use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc, Barrier, Condvar, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    task::{Context, Poll, Wake, Waker},
    thread,
    time::{Duration, Instant},
};

use bex2_blocking::{BlockingPool, spawn_blocking};

struct CondWaker {
    ready: Mutex<bool>,
    cv: Condvar,
}

impl CondWaker {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            ready: Mutex::new(false),
            cv: Condvar::new(),
        })
    }

    fn block_on<F: Future>(fut: F) -> F::Output {
        let state = Self::new();
        let waker = Waker::from(Arc::clone(&state));
        let mut cx = Context::from_waker(&waker);
        let mut fut = Box::pin(fut);
        loop {
            match Pin::as_mut(&mut fut).poll(&mut cx) {
                Poll::Ready(v) => return v,
                Poll::Pending => {
                    let mut guard = state.ready.lock().unwrap();
                    while !*guard {
                        guard = state.cv.wait(guard).unwrap();
                    }
                    *guard = false;
                }
            }
        }
    }
}

impl Wake for CondWaker {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        let mut guard = self.ready.lock().unwrap();
        *guard = true;
        self.cv.notify_one();
    }
}

#[test]
fn lazy_zero_threads_and_idle_reap() {
    let pool = BlockingPool::with_config(4, Duration::from_millis(40));
    assert_eq!(pool.live_threads(), 0, "0 threads before first submission");

    let val = CondWaker::block_on(pool.spawn_blocking(|| 40_i64 + 2));
    assert_eq!(val, 42);
    assert!(pool.live_threads() >= 1);

    let deadline = Instant::now() + Duration::from_secs(2);
    while pool.live_threads() > 0 {
        assert!(Instant::now() < deadline, "idle thread was not reaped");
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn global_singleton_is_process_wide() {
    let p1 = BlockingPool::global();
    let p2 = BlockingPool::global();
    assert!(std::ptr::eq(p1, p2));
    assert!(p1.max_threads() >= 64);

    let out = CondWaker::block_on(spawn_blocking(|| "hello from BlockingPool".to_owned()));
    assert_eq!(out, "hello from BlockingPool");
}

#[test]
fn concurrent_offload_and_queued_cancellation() {
    // 2-thread pool so we can fill both threads, enqueue a 3rd job, cancel it before
    // it starts, and verify the cancelled job NEVER executes!
    let pool = BlockingPool::with_config(2, Duration::from_secs(5));
    let gate = Arc::new(Barrier::new(3));
    let release = Arc::new((Mutex::new(false), Condvar::new()));

    let mut running_tasks = Vec::new();
    for _ in 0..2 {
        let g = Arc::clone(&gate);
        let r = Arc::clone(&release);
        running_tasks.push(pool.spawn_blocking(move || {
            g.wait();
            let (lock, cv) = &*r;
            let mut go = lock.lock().unwrap();
            while !*go {
                go = cv.wait(go).unwrap();
            }
            1_usize
        }));
    }

    // Wait until both pool threads are actively occupied.
    gate.wait();

    // Enqueue 64 tasks and immediately drop (cancel) half of them while queued!
    let executed_cancelled = Arc::new(AtomicUsize::new(0));
    let executed_live = Arc::new(AtomicUsize::new(0));
    let mut live_tasks = Vec::new();
    for i in 0..64 {
        if i % 2 == 0 {
            let ec = Arc::clone(&executed_cancelled);
            let task = pool.spawn_blocking(move || {
                ec.fetch_add(1, Ordering::SeqCst);
            });
            drop(task);
        } else {
            let el = Arc::clone(&executed_live);
            live_tasks.push(pool.spawn_blocking(move || {
                el.fetch_add(1, Ordering::SeqCst);
                i
            }));
        }
    }

    // Release the two blocking barrier threads.
    {
        let (lock, cv) = &*release;
        *lock.lock().unwrap() = true;
        cv.notify_all();
    }

    for t in running_tasks {
        assert_eq!(CondWaker::block_on(t), 1);
    }
    let mut sum = 0usize;
    for t in live_tasks {
        sum += CondWaker::block_on(t);
    }
    assert_eq!(executed_live.load(Ordering::SeqCst), 32);
    assert_eq!(
        executed_cancelled.load(Ordering::SeqCst),
        0,
        "dropped queued BlockingTasks must be skipped before running"
    );
    assert_eq!(sum, (0..64).filter(|i| i % 2 == 1).sum::<usize>());
}

#[test]
fn panic_propagates_without_killing_pool() {
    let pool = BlockingPool::with_config(1, Duration::from_secs(5));
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        CondWaker::block_on(pool.spawn_blocking(|| -> i32 {
            panic!("intentional blocking panic");
        }))
    }));
    assert!(caught.is_err());

    // Pool thread must remain healthy and serve subsequent jobs!
    let ok = Arc::new(AtomicBool::new(false));
    let ok_bg = Arc::clone(&ok);
    let v = CondWaker::block_on(pool.spawn_blocking(move || {
        ok_bg.store(true, Ordering::SeqCst);
        77
    }));
    assert_eq!(v, 77);
    assert!(ok.load(Ordering::SeqCst));
}

/// `NB-55`: Verifies `enqueue_job` immediately decrements `idle_threads` when notifying
/// an idle worker so a concurrent burst spawns up to `max_threads` without stalling.
#[test]
fn nb55_concurrent_burst_claims_idle_worker_and_spawns_up_to_concurrency() {
    let pool = BlockingPool::with_config(4, Duration::from_secs(5));

    // Warm up 1 worker and wait until it is idle.
    assert_eq!(CondWaker::block_on(pool.spawn_blocking(|| 1_u32)), 1);
    thread::sleep(Duration::from_millis(15));

    // Submit 4 jobs that MUST all run concurrently to pass a 4-party barrier!
    let barrier = Arc::new(Barrier::new(4));
    let mut tasks = Vec::new();
    for i in 0..4usize {
        let b = Arc::clone(&barrier);
        tasks.push(pool.spawn_blocking(move || {
            b.wait();
            i
        }));
    }
    let sum: usize = tasks.into_iter().map(CondWaker::block_on).sum();
    assert_eq!(sum, 6);
    assert_eq!(pool.live_threads(), 4);
}

/// `NB-62`: Verifies `spawn_blocking_cancellable` wires `BlockingTask::drop` directly
/// into `CancelFlag::is_cancelled()` so long-running polling loops exit promptly.
#[test]
fn nb62_spawn_blocking_cancellable_signals_cancel_flag_on_drop() {
    let pool = BlockingPool::with_config(2, Duration::from_secs(5));
    let started = Arc::new(AtomicBool::new(false));
    let observed_cancel = Arc::new(AtomicBool::new(false));

    let started_bg = Arc::clone(&started);
    let observed_bg = Arc::clone(&observed_cancel);
    let task = pool.spawn_blocking_cancellable(move |cancel| {
        started_bg.store(true, Ordering::Release);
        while !cancel.is_cancelled() {
            thread::sleep(Duration::from_millis(2));
        }
        observed_bg.store(true, Ordering::Release);
    });

    let deadline = Instant::now() + Duration::from_secs(2);
    while !started.load(Ordering::Acquire) {
        assert!(Instant::now() < deadline, "cancellable task did not start");
        thread::sleep(Duration::from_millis(1));
    }

    drop(task);

    let deadline = Instant::now() + Duration::from_secs(2);
    while !observed_cancel.load(Ordering::Acquire) {
        assert!(
            Instant::now() < deadline,
            "cancellable worker did not observe CancelFlag after BlockingTask drop"
        );
        thread::sleep(Duration::from_millis(2));
    }
}

/// `NB-75`: Verifies a panicking `spawn_blocking` closure preserves its panic payload cleanly,
/// never kills or poisons the worker thread, and dropping an already-panicked unpolled
/// `BlockingTask` never panics in `Drop`.
#[test]
fn nb75_blocking_panic_payload_and_drop_safety() {
    let pool = BlockingPool::with_config(1, Duration::from_secs(5));

    // 1. Panicking closure propagates payload cleanly on poll.
    let err = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        CondWaker::block_on(pool.spawn_blocking(|| -> i32 {
            panic!("nb75-blocking-boom");
        }))
    }))
    .expect_err("panicking BlockingTask must resume unwind");
    let msg = err
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| err.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("");
    assert!(
        msg.contains("nb75-blocking-boom"),
        "unexpected panic: {msg}"
    );

    // 2. Dropping an unpolled BlockingTask whose worker already panicked must never panic.
    let finished = Arc::new(AtomicBool::new(false));
    let finished_bg = Arc::clone(&finished);
    let task = pool.spawn_blocking(move || {
        finished_bg.store(true, Ordering::Release);
        panic!("nb75-unpolled-drop-boom");
    });
    let deadline = Instant::now() + Duration::from_secs(2);
    while !finished.load(Ordering::Acquire) {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    }
    thread::sleep(Duration::from_millis(5));
    drop(task);

    // 3. The single worker thread survived both panics!
    assert_eq!(CondWaker::block_on(pool.spawn_blocking(|| 123_i32)), 123);
}
