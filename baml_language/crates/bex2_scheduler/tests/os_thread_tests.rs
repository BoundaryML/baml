//! Scheduler-level unit & stress tests for `OsThreadHandle` / `OsThreadInner`:
//! - FIFO mailbox ordering, `is_current()`, and clean drain-on-drop
//! - Re-entrant `drain_pending()` (nested modal loop simulation)
//! - Active-loop claim / conflict / wake coalescing / re-entry
//! - STW GC safepoint never stalls on idle, busy, or loop-active `OsThread`s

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

fn post_closure<F: FnOnce() + Send + 'static>(handle: &Arc<OsThreadHandle>, f: F) -> bool {
    unsafe extern "C" fn run<F: FnOnce() + Send + 'static>(data: *mut c_void) {
        let f = unsafe { Box::from_raw(data.cast::<F>()) };
        f();
    }
    unsafe extern "C" fn drop_only<F: Send + 'static>(data: *mut c_void) {
        drop(unsafe { Box::from_raw(data.cast::<F>()) });
    }
    let data = Box::into_raw(Box::new(f)).cast::<c_void>();
    handle.inner().post_callback(run::<F>, drop_only::<F>, data)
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

    // Dropping our local handle requests shutdown AFTER draining all queued items.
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

    // Simulate a modal native loop calling `drain_pending()` re-entrantly while
    // already executing an outer callback on the same `OsThread`.
    assert!(post_closure(&t, move || {
        order_c.lock().unwrap().push("outer:start");
        let order_inner = Arc::clone(&order_c);
        assert!(post_closure(&t_c, move || {
            order_inner.lock().unwrap().push("nested:ran");
        }));
        t_c.inner().drain_pending();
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

    // 1. Idle on Condvar: STW completes immediately (OsThread is not a registered mutator).
    for _ in 0..5 {
        coord.with_stop_the_world(&mut mutator, |_| {});
    }

    // 2. Busy in a blocking Rust callback: STW completes immediately without waiting for the callback.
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

    // Must complete promptly even while `t` is completely blocked!
    let stw_count = Arc::new(AtomicUsize::new(0));
    for _ in 0..10 {
        let c = Arc::clone(&stw_count);
        coord.with_stop_the_world(&mut mutator, |_| {
            c.fetch_add(1, Ordering::Relaxed);
        });
    }
    assert_eq!(stw_count.load(Ordering::Relaxed), 10);

    // Release the blocked Rust callback.
    {
        let (lk, cv) = &*release;
        *lk.lock().unwrap() = true;
        cv.notify_one();
    }

    // 3. Active loop mode (`claim_loop` + `set_active_loop_wake`) with wake coalescing.
    assert_eq!(t.inner().claim_loop(), 0);
    assert_eq!(t.inner().claim_loop(), 1); // AlreadyInLoop
    let woken = Arc::new(AtomicBool::new(false));
    let woken_bg = Arc::clone(&woken);
    unsafe extern "C" fn wake_fn(data: *mut c_void) {
        let flag = unsafe { &*data.cast::<AtomicBool>() };
        flag.store(true, Ordering::Release);
    }
    unsafe extern "C" fn drop_wake(data: *mut c_void) {
        drop(unsafe { Arc::from_raw(data.cast::<AtomicBool>()) });
    }
    t.inner().set_active_loop_wake(
        Some(wake_fn),
        Some(drop_wake),
        Arc::into_raw(woken_bg).cast_mut().cast(),
    );

    let ran_in_loop = Arc::new(AtomicBool::new(false));
    let ran_bg = Arc::clone(&ran_in_loop);
    assert!(post_closure(&t, move || {
        ran_bg.store(true, Ordering::Release);
    }));
    assert!(woken.load(Ordering::Acquire));

    // STW while in ActiveLoop completes immediately.
    coord.with_stop_the_world(&mut mutator, |_| {});

    // Finish loop -> transitions back to Idle and drains queued callback cleanly.
    t.inner().finish_loop();
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !ran_in_loop.load(Ordering::Acquire) {
        assert!(
            std::time::Instant::now() < deadline,
            "callback did not drain after finish_loop"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}
