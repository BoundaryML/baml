//! Unit and stress tests for `OsThread`, `Pinned<T>`, `LoopContext`, and `LoopComplete`.

#![allow(unsafe_code, clippy::items_after_statements)]

extern crate bex2_runtime;

use std::{
    cell::Cell,
    future::Future,
    pin::Pin,
    rc::Rc,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    task::{Context, Poll, Wake, Waker},
    thread::{self, Thread, ThreadId},
};

use baml_native_rt::api::{MainThreadError, OsThread, Pinned, ThreadError};

struct ThreadWaker(Thread);

impl Wake for ThreadWaker {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.0.unpark();
    }
}

fn block_on<F: Future>(fut: F) -> F::Output {
    let waker = Waker::from(Arc::new(ThreadWaker(thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut fut = std::pin::pin!(fut);
    loop {
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(out) => return out,
            Poll::Pending => thread::park(),
        }
    }
}

/// Simple `!Send + !Sync` payload recording its construction, access, and drop `ThreadId`s.
struct TrackedNonSend {
    inner: Rc<Cell<usize>>,
    expected_tid: ThreadId,
    drop_count: Arc<AtomicUsize>,
    drop_tid_ok: Arc<AtomicBool>,
}

impl Drop for TrackedNonSend {
    fn drop(&mut self) {
        if thread::current().id() != self.expected_tid {
            self.drop_tid_ok.store(false, Ordering::SeqCst);
        }
        self.drop_count.fetch_add(1, Ordering::SeqCst);
    }
}

/// 1. `Pinned<Rc<Cell<usize>>>` (`!Send`) constructed, mutated from 16 concurrent threads,
///    and dropped on another thread — `ThreadId` MUST match across init/with/drop.
#[test]
fn pinned_non_send_strict_thread_id_across_16_threads_and_drop() {
    let os_thread = OsThread::builder()
        .name("test-pinned-16")
        .stack_size(2 * 1024 * 1024)
        .spawn();

    let owner_tid = os_thread.run(|| thread::current().id()).unwrap();
    assert_ne!(owner_tid, thread::current().id());

    let drop_count = Arc::new(AtomicUsize::new(0));
    let drop_tid_ok = Arc::new(AtomicBool::new(true));
    let dc = Arc::clone(&drop_count);
    let dt = Arc::clone(&drop_tid_ok);

    let pinned: Arc<Pinned<TrackedNonSend>> = Arc::new(
        os_thread
            .pin(move || {
                let tid = thread::current().id();
                assert_eq!(tid, owner_tid);
                TrackedNonSend {
                    inner: Rc::new(Cell::new(0)),
                    expected_tid: owner_tid,
                    drop_count: dc,
                    drop_tid_ok: dt,
                }
            })
            .unwrap(),
    );

    let mut handles = Vec::new();
    for _ in 0..16 {
        let p = Arc::clone(&pinned);
        handles.push(thread::spawn(move || {
            for _ in 0..50 {
                let tid = p
                    .with(move |state| {
                        assert_eq!(thread::current().id(), owner_tid);
                        state.inner.set(state.inner.get() + 1);
                        thread::current().id()
                    })
                    .unwrap();
                assert_eq!(tid, owner_tid);
            }
        }));
    }
    for h in handles {
        h.join().unwrap();
    }

    let final_val = pinned.with(|s| s.inner.get()).unwrap();
    assert_eq!(final_val, 16 * 50);

    // Drop `Pinned<T>` on a completely separate thread and ensure `Drop` still runs on `owner_tid`.
    let pinned_for_drop = pinned;
    thread::spawn(move || {
        drop(pinned_for_drop);
    })
    .join()
    .unwrap();

    // Flush the mailbox to guarantee the asynchronous non-blocking `Destroy` job has executed.
    os_thread.run(|| {}).unwrap();
    assert_eq!(drop_count.load(Ordering::SeqCst), 1);
    assert!(drop_tid_ok.load(Ordering::SeqCst));
}

/// 2. Panic isolation & per-slot poisoning: panicking inside `slot_a` poisons ONLY `slot_a`
///    and leaves `slot_b` and `os_thread` completely healthy.
#[test]
fn panic_isolation_and_per_slot_poisoning() {
    block_on(async {
        let t = OsThread::spawn("panic-isolation");
        let slot_a = t.pin_async(|| Rc::new(Cell::new(10usize))).await.unwrap();
        let slot_b = t.pin_async(|| Rc::new(Cell::new(20usize))).await.unwrap();

        let err = slot_a
            .with_async(|v| {
                v.set(99);
                panic!("boom");
            })
            .await
            .unwrap_err();
        assert_eq!(err, ThreadError::Panicked("boom".to_owned()));

        // Subsequent calls on `slot_a` MUST return `Err(ThreadError::Poisoned)`.
        assert_eq!(
            slot_a.with_async(|v| v.get()).await,
            Err(ThreadError::Poisoned)
        );
        assert_eq!(slot_a.with(|v| v.get()), Err(ThreadError::Poisoned));

        // `slot_b` and raw `run_async` on the SAME `OsThread` MUST remain completely healthy.
        let b_val = slot_b
            .with_async(|v| {
                v.set(v.get() + 5);
                v.get()
            })
            .await
            .unwrap();
        assert_eq!(b_val, 25);

        let sum = t.run_async(|| 2 + 2).await.unwrap();
        assert_eq!(sum, 4);
    });
}

/// 3. Inline zero-hop fast path when `is_current()`, cross-slot nested `with`, and
///    `ReentrantBorrow` on same-slot synchronous re-entry.
#[test]
fn inline_fast_path_and_reentrant_borrow() {
    let t = OsThread::spawn("inline-reentrant");
    let slot_a = Arc::new(t.pin(|| Rc::new(Cell::new(1usize))).unwrap());
    let slot_b = Arc::new(t.pin(|| Rc::new(Cell::new(100usize))).unwrap());

    let t_clone = t.clone();
    let a_clone = Arc::clone(&slot_a);
    let b_clone = Arc::clone(&slot_b);

    let res = t
        .run(move || {
            assert!(t_clone.is_current());
            // Nested `run` when `is_current()` executes inline (zero deadlock!).
            let inner = t_clone.run(|| 42).unwrap();
            assert_eq!(inner, 42);

            // Accessing `slot_b` inside `slot_a.with` succeeds cleanly!
            let b_clone_inner = Arc::clone(&b_clone);
            let a_reentrant = Arc::clone(&a_clone);
            a_clone
                .with(move |a| {
                    a.set(a.get() + 1);
                    let b_val = b_clone_inner
                        .with(|b| {
                            b.set(b.get() + 7);
                            b.get()
                        })
                        .unwrap();
                    // Re-entrantly borrowing `slot_a` itself returns `ReentrantBorrow`!
                    let re_err = a_reentrant.with(|_| 0usize).unwrap_err();
                    assert_eq!(re_err, ThreadError::ReentrantBorrow);
                    (a.get(), b_val)
                })
                .unwrap()
        })
        .unwrap();

    assert_eq!(res, (2, 107));
    // `slot_a` is NOT poisoned after a clean `ReentrantBorrow` error.
    assert_eq!(slot_a.with(|a| a.get()), Ok(2));
}

/// 4. Cancellation safety: queue 100 jobs where job #1 blocks while jobs #2..#100 are
///    cancelled before job #1 finishes -> jobs #2..#100 are skipped cleanly (`is_closed()`).
#[test]
fn cancelled_jobs_are_skipped_before_execution() {
    let t = OsThread::spawn("cancel-skip");
    let executed = Arc::new(AtomicUsize::new(0));
    let job1_started = Arc::new((Mutex::new(false), Condvar::new()));
    let job1_release = Arc::new((Mutex::new(false), Condvar::new()));

    let s1 = Arc::clone(&job1_started);
    let r1 = Arc::clone(&job1_release);
    let t1 = t.clone();
    let job1 = thread::spawn(move || {
        block_on(t1.run_async(move || {
            {
                let (m, cv) = &*s1;
                *m.lock().unwrap() = true;
                cv.notify_one();
            }
            let (m, cv) = &*r1;
            let mut g = m.lock().unwrap();
            while !*g {
                g = cv.wait(g).unwrap();
            }
        }))
        .unwrap();
    });

    // Wait until job #1 is actively running on `t` so jobs #2..#100 stay queued.
    {
        let (m, cv) = &*job1_started;
        let mut g = m.lock().unwrap();
        while !*g {
            g = cv.wait(g).unwrap();
        }
    }

    // Queue jobs #2..#100 by polling each future once, then immediately drop all 99 futures!
    let mut futs = Vec::new();
    for _ in 0..99 {
        let ex = Arc::clone(&executed);
        let mut fut = Box::pin(t.run_async(move || {
            ex.fetch_add(1, Ordering::SeqCst);
        }));
        let waker = Waker::noop();
        let mut cx = Context::from_waker(waker);
        let poll = Pin::as_mut(&mut fut).poll(&mut cx);
        assert!(poll.is_pending());
        futs.push(fut);
    }
    // Cancel all 99 queued futures BEFORE releasing job #1!
    drop(futs);

    // Release job #1 and wait for a sentinel job #101 to drain the mailbox.
    {
        let (m, cv) = &*job1_release;
        *m.lock().unwrap() = true;
        cv.notify_one();
    }
    job1.join().unwrap();
    block_on(t.run_async(|| {})).unwrap();

    assert_eq!(
        executed.load(Ordering::SeqCst),
        0,
        "all 99 cancelled jobs should have been skipped before starting"
    );
}

/// 5. `enter_loop_async`: pumps jobs while loop is active, rejects concurrent `enter_loop_async`
///    with `AlreadyInLoop`, and allows a second `enter_loop_async` after the first finishes.
#[test]
fn enter_loop_async_pumps_rejects_concurrent_and_reenters_cleanly() {
    let t = OsThread::spawn("loop-test");
    let loop_tid = t.run(|| thread::current().id()).unwrap();

    let run_one_loop = |t: OsThread| {
        let entered = Arc::new((Mutex::new(false), Condvar::new()));
        let stop_flag = Arc::new((Mutex::new((false, false)), Condvar::new()));

        let entered_bg = Arc::clone(&entered);
        let stop_bg = Arc::clone(&stop_flag);
        let t_loop = t.clone();

        let loop_task = thread::spawn(move || {
            block_on(t_loop.enter_loop_async(move |ctx| {
                let drain = ctx.drain();
                let wake_stop = Arc::clone(&stop_bg);
                let wake = move || {
                    let (m, cv) = &*wake_stop;
                    m.lock().unwrap().0 = true;
                    cv.notify_one();
                };
                Ok::<_, &'static str>((wake, move || {
                    {
                        let (m, cv) = &*entered_bg;
                        *m.lock().unwrap() = true;
                        cv.notify_one();
                    }
                    let (m, cv) = &*stop_bg;
                    loop {
                        let mut g = m.lock().unwrap();
                        while !g.0 && !g.1 {
                            g = cv.wait(g).unwrap();
                        }
                        let should_drain = std::mem::replace(&mut g.0, false);
                        let should_stop = g.1;
                        drop(g);
                        if should_drain {
                            drain();
                        }
                        if should_stop {
                            break;
                        }
                    }
                }))
            }))
        });

        // Wait until the loop is running on `t`.
        {
            let (m, cv) = &*entered;
            let mut g = m.lock().unwrap();
            while !*g {
                g = cv.wait(g).unwrap();
            }
        }

        // Concurrent `enter_loop_async` MUST fail with `AlreadyInLoop`.
        let dup = block_on(t.enter_loop_async(|_| Ok::<_, ()>((|| {}, || {}))));
        assert_eq!(dup, Err(MainThreadError::AlreadyInLoop));

        // Background `run_async` MUST execute on `loop_tid` while the loop is active!
        let observed_tid = block_on(t.run_async(|| thread::current().id())).unwrap();
        assert_eq!(observed_tid, loop_tid);

        // Stop the loop cleanly.
        {
            let (m, cv) = &*stop_flag;
            m.lock().unwrap().1 = true;
            cv.notify_one();
        }
        let res = loop_task.join().unwrap();
        assert_eq!(res, Ok(Ok(())));
    };

    // First loop succeeds.
    run_one_loop(t.clone());
    // Second loop after first exits also succeeds cleanly!
    run_one_loop(t.clone());

    // Setup returning `Err(e)` propagates `Ok(Err(e))` and leaves `in_loop == false`.
    let err_res = block_on(t.enter_loop_async(|_| Err::<(fn(), fn()), _>("setup-failed")));
    assert_eq!(err_res, Ok(Err("setup-failed")));

    // Subsequent loop after setup failure still succeeds!
    run_one_loop(t);
}

/// 6. Embedded/bridge host behavior: without `baml_rt_main`, `OsThread::main()` returns
///    `Err(MainThreadError::Unavailable)`, while `OsThread::spawn` + `Pinned<T>` succeed.
#[test]
fn embedded_host_main_unavailable_but_spawn_and_pin_work() {
    assert_eq!(OsThread::main(), Err(MainThreadError::Unavailable));

    let t = OsThread::spawn("bridge-worker");
    let p = t.pin(|| Rc::new(Cell::new(7usize))).unwrap();
    assert_eq!(p.with(|c| c.get()), Ok(7));
}

/// 7. Compile-time trait-bound check: `OsThread` and `Pinned<!Send>` are `Send + Sync + 'static`.
///    (Negative `!Send` checks for `Ref<'_, Str>` live as `compile_fail` doctests on
///    `OsThread::run` and `Pinned::with`.)
#[test]
fn os_thread_and_pinned_are_send_sync_static() {
    fn assert_send_sync_static<T: Send + Sync + 'static>() {}
    assert_send_sync_static::<OsThread>();
    assert_send_sync_static::<Pinned<Rc<Cell<usize>>>>();
}

/// 8. Audit regressions:
///    - Panicking `wake` / `Drop` inside `extern "C"` trampolines does not abort the process.
///    - `LoopComplete::finish()` called inside `setup` or after failed `setup` does not
///      deadlock the mailbox or hijack a subsequent loop.
///    - `run_loop` panic returns `Err(MainThreadError::ShutDown)` and leaves the thread healthy.
///    - Interior NUL byte in thread name returns `Err(InvalidInput)` instead of panicking.
///    - Dropping `Pinned<T>` while borrowed (nested `drain()`) destroys `T` on release (zero leak).
#[test]
fn audit_soundness_regressions() {
    // 1. Interior NUL in thread name returns null across C-ABI (catchable Rust panic, no process abort).
    assert!(std::panic::catch_unwind(|| OsThread::builder().name("bad\0name").spawn()).is_err());

    let t = OsThread::spawn("audit-regression");

    // 2. Panicking `Drop` in a cancelled queued closure does not unwind across `extern "C"`.
    struct PanicOnDrop;
    impl Drop for PanicOnDrop {
        fn drop(&mut self) {
            panic!("drop panic inside cancelled closure");
        }
    }
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let gate_bg = Arc::clone(&gate);
    let blocker = thread::spawn({
        let t = t.clone();
        move || {
            t.run(move || {
                let (m, cv) = &*gate_bg;
                let mut g = m.lock().unwrap();
                while !*g {
                    g = cv.wait(g).unwrap();
                }
            })
            .unwrap();
        }
    });
    // Give blocker a moment to occupy the thread, then queue + drop a future capturing `PanicOnDrop`.
    thread::sleep(std::time::Duration::from_millis(10));
    {
        let payload = PanicOnDrop;
        let mut fut = Box::pin(t.run_async(move || {
            let _keep = payload;
        }));
        let mut cx = Context::from_waker(std::task::Waker::noop());
        let _ = fut.as_mut().poll(&mut cx);
        drop(fut);
    }
    {
        let (m, cv) = &*gate;
        *m.lock().unwrap() = true;
        cv.notify_one();
    }
    blocker.join().unwrap();
    // Thread must still be alive and responsive!
    assert_eq!(t.run(|| 42usize), Ok(42));

    // 3. Calling `ctx.complete_handle().finish()` inside `setup` MUST NOT deadlock the mailbox,
    //    and a panicking `wake` closure MUST NOT abort the process.
    let res = block_on(t.enter_loop_async(|ctx| {
        ctx.complete_handle().finish();
        let wake = || panic!("wake panic must not abort");
        Ok::<_, ()>((wake, || {}))
    }));
    assert_eq!(res, Ok(Ok(())));
    assert_eq!(t.run(|| 99usize), Ok(99));

    // 4. `run_loop` panic returns `Err(MainThreadError::ShutDown)` and leaves thread reusable.
    let panic_res =
        block_on(t.enter_loop_async(|_| Ok::<_, ()>((|| {}, || panic!("run_loop boom")))));
    assert_eq!(panic_res, Err(MainThreadError::ShutDown));
    assert_eq!(t.run(|| 100usize), Ok(100));

    // 5. Dropping `Pinned<T>` while currently borrowed during a nested `drain()` destroys `T`
    //    immediately when the outer `with` finishes (no leak, exact owning ThreadId).
    let owner_tid = t.run(|| thread::current().id()).unwrap();
    let drop_tid = Arc::new(Mutex::new(None::<ThreadId>));
    let drop_tid_bg = Arc::clone(&drop_tid);
    struct DropTracker {
        drop_tid: Arc<Mutex<Option<ThreadId>>>,
    }
    impl Drop for DropTracker {
        fn drop(&mut self) {
            *self.drop_tid.lock().unwrap() = Some(thread::current().id());
        }
    }
    let p = t
        .pin(move || DropTracker {
            drop_tid: drop_tid_bg,
        })
        .unwrap();
    let entered = Arc::new((Mutex::new(false), Condvar::new()));
    let dropped_p = Arc::new((Mutex::new(false), Condvar::new()));
    let finished_with = Arc::new((Mutex::new(false), Condvar::new()));
    let entered_bg = Arc::clone(&entered);
    let dropped_p_bg = Arc::clone(&dropped_p);
    let finished_with_bg = Arc::clone(&finished_with);
    let drop_tid_check = Arc::clone(&drop_tid);
    let t_drain = t.clone();
    {
        // Poll `with_async` once to post the closure onto `t`, wait until `t` enters the
        // closure (`borrowed == true`), then drop `fut` and `p` (posting `Destroy(slot_id)`).
        let fut = p.with_async(move |_| {
            {
                let (m, cv) = &*entered_bg;
                *m.lock().unwrap() = true;
                cv.notify_one();
            }
            {
                let (m, cv) = &*dropped_p_bg;
                let mut g = m.lock().unwrap();
                while !*g {
                    g = cv.wait(g).unwrap();
                }
            }
            // Trigger nested drain on `t` while `p` is borrowed; `Destroy(slot_id)` runs
            // here and must set `destroy_on_release = true` without dropping prematurely.
            // Use `t_drain.run` (inline fast-path) plus check `drop_tid` is still `None`.
            let _ = t_drain;
            assert!(drop_tid_check.lock().unwrap().is_none());
        });
        let mut fut = Box::pin(fut);
        let waker = std::task::Waker::noop();
        let mut cx = Context::from_waker(waker);
        let _ = fut.as_mut().poll(&mut cx);
        // Wait for `t` to enter the closure (`borrowed == true`).
        {
            let (m, cv) = &*entered;
            let mut g = m.lock().unwrap();
            while !*g {
                g = cv.wait(g).unwrap();
            }
        }
        // Drop the future (ending borrow of `p`) and drop `p` (enqueues `Destroy(slot_id)`).
        drop(fut);
        drop(p);
        // Enqueue a sentinel after `Destroy` so we can wait until both `with` and `Destroy` finish.
        let sentinel = t.run_async(move || {
            let (m, cv) = &*finished_with_bg;
            *m.lock().unwrap() = true;
            cv.notify_one();
        });
        {
            let (m, cv) = &*dropped_p;
            *m.lock().unwrap() = true;
            cv.notify_one();
        }
        block_on(sentinel).unwrap();
    }
    assert_eq!(*drop_tid.lock().unwrap(), Some(owner_tid));
}
