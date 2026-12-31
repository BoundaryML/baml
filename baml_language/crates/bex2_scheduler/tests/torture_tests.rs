//! 5. `IoPollerOps` + naked `baml_rt_async_await` + `baml_rt_arm_native_timer_cancellable`
#![cfg(not(stackless))]
#![cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#![allow(
    unsafe_code,
    clippy::cast_ptr_alignment,
    clippy::items_after_statements,
    clippy::print_stderr,
    clippy::cast_possible_wrap,
    clippy::cast_possible_truncation
)]

use std::{
    ffi::c_void,
    future::Future,
    pin::Pin,
    ptr,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering},
    },
    task::{Context, Poll, Waker},
    thread,
    time::{Duration, Instant},
};

use bex2_abi::{OSWorker, Runtime, value_as_raw_ptr, value_to_parts};
use bex2_heap::StackMaps;
use bex2_heap_types::Value;
use bex2_scheduler::{
    BexScheduler, BexTask, CancelNode, CancelTokenInner, IoPollerOps, IoWakeCallbackFn,
    NATIVE_ASYNC_DONE, NATIVE_ASYNC_WAIT, NativeAsyncOps, baml_rt_arm_native_timer_cancellable,
    baml_rt_cancel_native_future, baml_rt_drop_native_future_handle, baml_rt_future_cancel,
    baml_rt_nf_waker_clone, baml_rt_nf_waker_drop, baml_rt_nf_waker_wake,
    baml_rt_nf_waker_wake_by_ref, baml_rt_spawn_closure_typed, baml_rt_spawn_native_future,
    future_status, monotonic_now_ns, register_io_poller_raw, register_native_async_ops,
    value_as_future, wake_task_from_io,
};
use bex2_scheduler_test_support::{
    RustRootTask, alloc_rust_task_closure, task_async_await, task_await_future, task_sleep_ns,
    task_yield,
};

#[test]
fn torture_high_fanout_20k_cancellation_vma_ceiling_and_zero_leaks() {
    const FANOUT: usize = 20_000;
    static PARKED_COUNT: AtomicUsize = AtomicUsize::new(0);
    static CANCELLED_COUNT: AtomicUsize = AtomicUsize::new(0);
    static PARENT_WAS_SHARDED: AtomicBool = AtomicBool::new(false);

    PARKED_COUNT.store(0, Ordering::SeqCst);
    CANCELLED_COUNT.store(0, Ordering::SeqCst);
    PARENT_WAS_SHARDED.store(false, Ordering::SeqCst);

    unsafe extern "C" fn sleeping_child(
        worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        PARKED_COUNT.fetch_add(1, Ordering::Relaxed);
        let w = unsafe { task_sleep_ns(worker, 60_000_000_000, false) };
        if unsafe { (*w).has_exception() } {
            CANCELLED_COUNT.fetch_add(1, Ordering::Relaxed);
        } else if !out.is_null() {
            unsafe { *out = Value::int(1) };
        }
        w
    }

    unsafe extern "C" fn fanout_parent(
        worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let mut w = worker;
        let child_clo = unsafe { alloc_rust_task_closure(&mut *w, sleeping_child, &[]) };
        let mark = unsafe { (*w).root_mark() };
        let r_clo = unsafe { (*w).push_root(child_clo) };

        // Spawn 20,000 children directly via `baml_rt_spawn_closure_typed` (zero Plan alloc, zero stack switch!).
        for _ in 0..FANOUT {
            let clo_now = unsafe { (*w).get_root(r_clo) };
            let (ch, cp) = value_to_parts(clo_now);
            let mut fut_out = Value::NULL;
            unsafe { baml_rt_spawn_closure_typed(w, ch, cp, 0, 0, &raw mut fut_out) };
        }
        unsafe { (*w).pop_roots_to(mark) };

        let parent_task = unsafe { (&*w).ext.current_task.cast::<BexTask>() };
        if !parent_task.is_null() && unsafe { (*parent_task).cancel.is_sharded() } {
            PARENT_WAS_SHARDED.store(true, Ordering::Release);
        }

        w = unsafe { task_sleep_ns(w, 60_000_000_000, false) };
        if !out.is_null() && !unsafe { (*w).has_exception() } {
            unsafe { *out = Value::int(0) };
        }
        w
    }

    unsafe extern "C" fn root_driver(
        worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let mut w = worker;
        let parent_clo = unsafe { alloc_rust_task_closure(&mut *w, fanout_parent, &[]) };
        let (ph, pp) = value_to_parts(parent_clo);
        let mut parent_fut = Value::NULL;
        unsafe { baml_rt_spawn_closure_typed(w, ph, pp, 0, 0, &raw mut parent_fut) };

        unsafe { (&mut *w).set_global(0, parent_fut) };

        // Wait until all 20,000 children have started and entered sleep (or timeout after 60s
        // to accommodate `BAML_GC_STRESS=1` + `gc_verifier` running 20,000 STW GCs).
        let wait_start = Instant::now();
        while PARKED_COUNT.load(Ordering::Relaxed) < FANOUT
            && wait_start.elapsed() < Duration::from_secs(60)
        {
            w = unsafe { task_sleep_ns(w, 2_000_000, false) };
        }
        assert_eq!(
            PARKED_COUNT.load(Ordering::Relaxed),
            FANOUT,
            "all {FANOUT} children should have started and parked"
        );

        w = unsafe { task_sleep_ns(w, 5_000_000, false) };
        let cancel_start = Instant::now();
        let pfut_now = unsafe { (&*w).get_global(0) };
        let (fh, fp) = value_to_parts(pfut_now);
        let transitioned = unsafe { baml_rt_future_cancel(w, fh, fp) };
        assert_eq!(transitioned, 1, "parent future cancel must transition");

        let pfut_now = unsafe { (&*w).get_global(0) };
        let (w2, _res) = unsafe { task_await_future(w, pfut_now, false) };
        w = w2;
        assert!(
            unsafe { (*w).has_exception() },
            "parent future must settle Cancelled"
        );
        unsafe { (*w).clear_exception() };
        unsafe { (&mut *w).set_global(0, Value::NULL) };

        let sched = BexScheduler::from_worker(unsafe { &*w }).unwrap();
        let drain_start = Instant::now();
        while (CANCELLED_COUNT.load(Ordering::Relaxed) < FANOUT || sched.tasks.live_count() > 1)
            && drain_start.elapsed() < Duration::from_secs(60)
        {
            w = unsafe { task_sleep_ns(w, 2_000_000, false) };
        }
        let cancel_elapsed = cancel_start.elapsed();

        // The monitor trims after 250 ms. Do it here as if that time had passed.
        loop {
            let due = sched.stacks.trim_deadline_ns();
            if due == u64::MAX {
                break;
            }
            sched.stacks.trim(due);
        }
        eprintln!(
            "[torture_20k] cancelled {FANOUT} tasks in {:?}, arenas={}, scavenged={}, live_tasks={}, live_waiters={}",
            cancel_elapsed,
            sched.stacks.arena_count(),
            sched.stacks.scavenged_count(),
            sched.tasks.live_count(),
            sched.waiters.live_count(),
        );

        assert!(PARENT_WAS_SHARDED.load(Ordering::Acquire));
        assert_eq!(CANCELLED_COUNT.load(Ordering::Relaxed), FANOUT);
        assert!(
            sched.stacks.arena_count() <= 120,
            "expected <= 120 stack arenas for 20k tasks, got {}",
            sched.stacks.arena_count()
        );
        assert!(
            sched.stacks.scavenged_count() >= FANOUT / 2,
            "expected substantial madvise scavenging, got {}",
            sched.stacks.scavenged_count()
        );
        assert_eq!(
            sched.tasks.live_count(),
            1,
            "leaked BexTasks after 20k cancel"
        );
        assert_eq!(
            sched.waiters.live_count(),
            0,
            "leaked WaiterNodes after 20k cancel"
        );

        if !out.is_null() {
            unsafe { *out = Value::int(FANOUT as i64) };
        }
        w
    }

    let rt = Runtime::new(1, StackMaps::empty(), ptr::null());
    let sched = BexScheduler::with_worker_count(Arc::clone(&rt), 8);
    let mut worker = OSWorker::new(rt);

    let res = unsafe { sched.run_rust_root_task(&mut worker, root_driver, ptr::null(), 0) };
    assert!(!worker.has_exception());
    assert_eq!(res.as_int(), Some(FANOUT as i64));
    assert_eq!(sched.tasks.live_count(), 0, "root task must also be freed");
    assert_eq!(sched.waiters.live_count(), 0);
    sched.detach();
}

/// The memory of a burst of tasks goes back to the system while the program does
/// nothing at all.
#[cfg(target_os = "linux")]
#[test]
fn torture_idle_program_returns_stack_memory() {
    const FANOUT: usize = 4_000;
    static STARTED: AtomicUsize = AtomicUsize::new(0);

    fn resident_kib() -> usize {
        let status = std::fs::read_to_string("/proc/self/status").unwrap();
        let line = status.lines().find(|l| l.starts_with("RssAnon:")).unwrap();
        line.split_whitespace().nth(1).unwrap().parse().unwrap()
    }

    unsafe extern "C" fn child(
        worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        _out: *mut Value,
    ) -> *mut OSWorker {
        // Touch 16 KiB of stack, then keep it until all tasks have started.
        std::hint::black_box(&mut [1_u8; 16 * 1024]);
        STARTED.fetch_add(1, Ordering::Relaxed);
        let mut w = worker;
        while STARTED.load(Ordering::Relaxed) < FANOUT {
            w = unsafe { task_sleep_ns(w, 1_000_000, false) };
        }
        w
    }

    unsafe extern "C" fn root(
        worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let mut w = worker;
        let clo = unsafe { alloc_rust_task_closure(&mut *w, child, &[]) };
        unsafe { (&mut *w).set_global(0, clo) };
        for _ in 0..FANOUT {
            let (hdr, pay) = value_to_parts(unsafe { (&*w).get_global(0) });
            let mut fut = Value::NULL;
            unsafe { baml_rt_spawn_closure_typed(w, hdr, pay, 0, 0, &raw mut fut) };
        }
        let sched = BexScheduler::from_worker(unsafe { &*w }).unwrap();
        while sched.tasks.live_count() > 1 {
            w = unsafe { task_sleep_ns(w, 1_000_000, false) };
        }
        let before = resident_kib();
        let excess = sched.stacks.warm_count() - sched.stacks.max_warm_stacks();
        assert!(excess > FANOUT / 2);

        // This thread blocks, and no task is left to run.
        let deadline = Instant::now() + Duration::from_secs(10);
        while sched.stacks.scavenged_count() < excess && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        let after = resident_kib();
        eprintln!("[torture_idle] resident {before} KiB after the burst, {after} KiB once idle");
        let returned = before.saturating_sub(after);
        assert!(returned > FANOUT / 2 * 16, "only {returned} KiB went back");
        unsafe { *out = Value::int(1) };
        w
    }

    let rt = Runtime::new(1, StackMaps::empty(), ptr::null());
    let sched = BexScheduler::with_worker_count(Arc::clone(&rt), 4);
    let mut worker = OSWorker::new(rt);
    let res = unsafe { sched.run_rust_root_task(&mut worker, root, ptr::null(), 0) };
    assert_eq!(res.as_int(), Some(1));
    sched.detach();
}

#[test]
fn torture_preemption_prevents_starvation_under_n_infinite_cpu_loops() {
    const WORKERS: usize = 4;
    static STOP_LOOPS: AtomicBool = AtomicBool::new(false);
    static PREEMPT_YIELDS: AtomicUsize = AtomicUsize::new(0);
    static TIMER_LATENCY_MS: AtomicU64 = AtomicU64::new(u64::MAX);
    static LOOPS_STARTED: AtomicUsize = AtomicUsize::new(0);

    STOP_LOOPS.store(false, Ordering::SeqCst);
    PREEMPT_YIELDS.store(0, Ordering::SeqCst);
    TIMER_LATENCY_MS.store(u64::MAX, Ordering::SeqCst);

    unsafe extern "C" fn cpu_hog_loop(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        LOOPS_STARTED.fetch_add(1, Ordering::SeqCst);
        let mut acc: u64 = 0;
        while !STOP_LOOPS.load(Ordering::Relaxed) {
            for _ in 0..1024 {
                acc = acc.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            }
            let limit = unsafe { (&*worker).header.stack_limit.load(Ordering::Relaxed) } as isize;
            if limit < 0 {
                let saved = unsafe { (*worker).saved_stack_limit() };
                unsafe { (*worker).set_task_stack_limit(saved) };
                if let Some(sched) = BexScheduler::from_worker(unsafe { &*worker })
                    && sched.take_preempt_request_from_anchor(unsafe { &*worker })
                {
                    PREEMPT_YIELDS.fetch_add(1, Ordering::Relaxed);
                    worker = unsafe { task_yield(worker) };
                }
            }
        }
        if !out.is_null() {
            unsafe { *out = Value::int((acc & 0xFFFF) as i64) };
        }
        worker
    }

    unsafe extern "C" fn latency_sensitive_timer(
        worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        // A worker that has not picked up a loop yet could fire the timer without
        // any preemption, so first wait until every loop has started.
        let mut w = worker;
        while LOOPS_STARTED.load(Ordering::SeqCst) < WORKERS {
            w = unsafe { task_sleep_ns(w, 1_000_000, false) };
        }
        let start = Instant::now();
        w = unsafe { task_sleep_ns(w, 5_000_000, false) };
        let ms = start.elapsed().as_millis() as u64;
        TIMER_LATENCY_MS.store(ms, Ordering::SeqCst);
        if !out.is_null() {
            unsafe { *out = Value::int(ms as i64) };
        }
        w
    }

    unsafe extern "C" fn root_preempt_test(
        worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let mut w = worker;
        let hog_clo = unsafe { alloc_rust_task_closure(&mut *w, cpu_hog_loop, &[]) };
        unsafe { (&mut *w).set_global(0, hog_clo) };
        let timer_clo = unsafe { alloc_rust_task_closure(&mut *w, latency_sensitive_timer, &[]) };
        unsafe { (&mut *w).set_global(1, timer_clo) };

        for i in 0..WORKERS {
            let clo = unsafe { (&*w).get_global(0) };
            let (ch, cp) = value_to_parts(clo);
            let mut fut = Value::NULL;
            unsafe { baml_rt_spawn_closure_typed(w, ch, cp, 0, 0, &raw mut fut) };
            unsafe { (&mut *w).set_global(2 + i, fut) };
        }

        let tclo = unsafe { (&*w).get_global(1) };
        let (th, tp) = value_to_parts(tclo);
        let mut timer_fut = Value::NULL;
        unsafe { baml_rt_spawn_closure_typed(w, th, tp, 0, 0, &raw mut timer_fut) };
        unsafe { (&mut *w).set_global(2 + WORKERS, timer_fut) };

        let tfut_now = unsafe { (&*w).get_global(2 + WORKERS) };
        let (w2, _res) = unsafe { task_await_future(w, tfut_now, false) };
        w = w2;

        STOP_LOOPS.store(true, Ordering::SeqCst);
        for i in 0..WORKERS {
            let hfut = unsafe { (&*w).get_global(2 + i) };
            let (wn, _) = unsafe { task_await_future(w, hfut, false) };
            w = wn;
        }
        for i in 0..(3 + WORKERS) {
            unsafe { (&mut *w).set_global(i, Value::NULL) };
        }

        if !out.is_null() {
            unsafe { *out = Value::int(TIMER_LATENCY_MS.load(Ordering::SeqCst) as i64) };
        }
        w
    }

    let rt = Runtime::new(3 + WORKERS, StackMaps::empty(), ptr::null());
    let sched = BexScheduler::with_worker_count(Arc::clone(&rt), WORKERS);
    let mut worker = OSWorker::new(rt);

    let res = unsafe { sched.run_rust_root_task(&mut worker, root_preempt_test, ptr::null(), 0) };
    assert!(!worker.has_exception());
    let elapsed_ms = res.as_int().expect("timer latency ms");
    eprintln!(
        "[torture_preempt] timer completed in {elapsed_ms} ms under {WORKERS} saturated CPU loops (preempt_yields={})",
        PREEMPT_YIELDS.load(Ordering::Relaxed)
    );
    assert!(
        elapsed_ms < 50,
        "timer task starved under {WORKERS} infinite CPU loops: took {elapsed_ms} ms (>= 50 ms)!"
    );
    assert!(
        PREEMPT_YIELDS.load(Ordering::Relaxed) >= 1,
        "expected cooperative preemption to trigger at least once"
    );
    sched.detach();
}

#[test]
fn torture_native_future_task_concurrent_execution_and_cancellation() {
    static COMPLETED: AtomicUsize = AtomicUsize::new(0);
    static CANCELLED_DROPS: AtomicUsize = AtomicUsize::new(0);
    static C_ABI_DONE: AtomicUsize = AtomicUsize::new(0);
    static C_ABI_DROPPED: AtomicUsize = AtomicUsize::new(0);

    COMPLETED.store(0, Ordering::SeqCst);
    CANCELLED_DROPS.store(0, Ordering::SeqCst);
    C_ABI_DONE.store(0, Ordering::SeqCst);
    C_ABI_DROPPED.store(0, Ordering::SeqCst);

    struct MultiStepNativeFuture {
        step: u32,
        ext_ready: Arc<AtomicBool>,
        ext_waker: Arc<Mutex<Option<Waker>>>,
        spawned_thread: bool,
    }

    impl Future for MultiStepNativeFuture {
        type Output = ();

        fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
            if self.step == 0 {
                self.step = 1;
                cx.waker().wake_by_ref();
                return Poll::Pending;
            }
            if !self.ext_ready.load(Ordering::Acquire) {
                *self.ext_waker.lock().unwrap() = Some(cx.waker().clone());
                if !self.spawned_thread {
                    self.spawned_thread = true;
                    let r = Arc::clone(&self.ext_ready);
                    let w = Arc::clone(&self.ext_waker);
                    thread::spawn(move || {
                        thread::sleep(Duration::from_millis(2));
                        r.store(true, Ordering::Release);
                        if let Some(waker) = w.lock().unwrap().take() {
                            waker.wake();
                        }
                    });
                }
                if !self.ext_ready.load(Ordering::Acquire) {
                    return Poll::Pending;
                }
            }
            COMPLETED.fetch_add(1, Ordering::Relaxed);
            Poll::Ready(())
        }
    }

    struct NeverReadyFuture {
        #[allow(dead_code)]
        waker_slot: Option<Waker>,
    }

    impl Future for NeverReadyFuture {
        type Output = ();
        fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
            self.waker_slot = Some(cx.waker().clone());
            Poll::Pending
        }
    }

    impl Drop for NeverReadyFuture {
        fn drop(&mut self) {
            CANCELLED_DROPS.fetch_add(1, Ordering::Relaxed);
        }
    }

    struct CAbiState {
        polls: AtomicU32,
    }

    unsafe extern "C" fn c_abi_poll(data: *mut c_void, waker_data: *const c_void) -> u8 {
        let st = unsafe { &*data.cast::<CAbiState>() };
        match st.polls.fetch_add(1, Ordering::Relaxed) {
            0 => {
                unsafe { baml_rt_nf_waker_wake_by_ref(waker_data) };
                1
            }
            1 => {
                let cloned1 = unsafe { baml_rt_nf_waker_clone(waker_data) };
                let cloned2 = unsafe { baml_rt_nf_waker_clone(waker_data) };
                unsafe { baml_rt_nf_waker_drop(cloned2) };
                unsafe { baml_rt_nf_waker_wake(cloned1) };
                1
            }
            _ => {
                C_ABI_DONE.fetch_add(1, Ordering::Relaxed);
                0
            }
        }
    }

    unsafe extern "C" fn c_abi_drop(data: *mut c_void) {
        if !data.is_null() {
            unsafe { drop(Box::from_raw(data.cast::<CAbiState>())) };
            C_ABI_DROPPED.fetch_add(1, Ordering::Relaxed);
        }
    }

    unsafe extern "C" fn root_nf_test(
        worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let mut w = worker;
        let sched = BexScheduler::from_worker(unsafe { &*w }).unwrap();

        let mut handles = Vec::new();
        for _ in 0..32 {
            handles.push(sched.spawn_native_future_ref(MultiStepNativeFuture {
                step: 0,
                ext_ready: Arc::new(AtomicBool::new(false)),
                ext_waker: Arc::new(Mutex::new(None)),
                spawned_thread: false,
            }));
        }

        let mut cancel_handles = Vec::new();
        for _ in 0..16 {
            cancel_handles
                .push(sched.spawn_native_future_ref(NeverReadyFuture { waker_slot: None }));
        }

        let mut c_handles = Vec::new();
        for i in 0..16 {
            let state = Box::into_raw(Box::new(CAbiState {
                polls: AtomicU32::new(0),
            }))
            .cast::<c_void>();
            let h = unsafe { baml_rt_spawn_native_future(w, state, c_abi_poll, c_abi_drop) };
            assert!(!h.is_null());
            if i % 4 == 0 {
                unsafe { baml_rt_cancel_native_future(h) };
            }
            c_handles.push(h);
        }

        w = unsafe { task_sleep_ns(w, 5_000_000, false) };
        for h in &cancel_handles {
            h.cancel();
        }

        let deadline = Instant::now() + Duration::from_secs(5);
        while (COMPLETED.load(Ordering::Relaxed) < 32
            || CANCELLED_DROPS.load(Ordering::Relaxed) < 16
            || !handles
                .iter()
                .all(bex2_scheduler::NativeFutureHandle::is_completed)
            || !cancel_handles
                .iter()
                .all(bex2_scheduler::NativeFutureHandle::is_completed)
            || C_ABI_DROPPED.load(Ordering::Relaxed) < 16)
            && Instant::now() < deadline
        {
            w = unsafe { task_sleep_ns(w, 2_000_000, false) };
        }

        for h in &handles {
            assert!(h.is_completed());
        }
        for h in &cancel_handles {
            assert!(h.is_completed());
        }
        for h in c_handles {
            unsafe { baml_rt_drop_native_future_handle(h) };
        }

        assert_eq!(COMPLETED.load(Ordering::Relaxed), 32);
        assert_eq!(CANCELLED_DROPS.load(Ordering::Relaxed), 16);
        assert_eq!(C_ABI_DROPPED.load(Ordering::Relaxed), 16);
        assert!(C_ABI_DONE.load(Ordering::Relaxed) >= 12);

        if !out.is_null() {
            unsafe { *out = Value::int(1) };
        }
        w
    }

    let rt = Runtime::new(1, StackMaps::empty(), ptr::null());
    let sched = BexScheduler::with_worker_count(Arc::clone(&rt), 4);
    let mut worker = OSWorker::new(rt);

    let res = unsafe { sched.run_rust_root_task(&mut worker, root_nf_test, ptr::null(), 0) };
    assert!(!worker.has_exception());
    assert_eq!(res.as_int(), Some(1));
    sched.detach();
}

#[test]
fn torture_escaped_child_cancellation_across_exited_middle_parent_and_ext_token() {
    static GRANDCHILD_CANCELLED: AtomicBool = AtomicBool::new(false);
    static TOKEN_CHILD_CANCELLED: AtomicBool = AtomicBool::new(false);
    static GRANDCHILD_PARKED: AtomicBool = AtomicBool::new(false);
    static TOKEN_CHILD_PARKED: AtomicBool = AtomicBool::new(false);

    GRANDCHILD_CANCELLED.store(false, Ordering::SeqCst);
    TOKEN_CHILD_CANCELLED.store(false, Ordering::SeqCst);
    GRANDCHILD_PARKED.store(false, Ordering::SeqCst);
    TOKEN_CHILD_PARKED.store(false, Ordering::SeqCst);

    unsafe extern "C" fn grandchild_body(
        worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        _out: *mut Value,
    ) -> *mut OSWorker {
        GRANDCHILD_PARKED.store(true, Ordering::Release);
        let w = unsafe { task_sleep_ns(worker, 60_000_000_000, false) };
        if unsafe { (*w).has_exception() } {
            GRANDCHILD_CANCELLED.store(true, Ordering::Release);
        }
        w
    }

    unsafe extern "C" fn middle_parent_body(
        worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let w = worker;
        let gc_clo = unsafe { alloc_rust_task_closure(&mut *w, grandchild_body, &[]) };
        let (ch, cp) = value_to_parts(gc_clo);
        let mut gc_fut = Value::NULL;
        unsafe { baml_rt_spawn_closure_typed(w, ch, cp, 0, 0, &raw mut gc_fut) };
        if !out.is_null() {
            unsafe { *out = gc_fut };
        }
        w
    }

    unsafe extern "C" fn grandparent_body(
        worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let mut w = worker;
        let mp_clo = unsafe { alloc_rust_task_closure(&mut *w, middle_parent_body, &[]) };
        let (mh, mp) = value_to_parts(mp_clo);
        let mut mp_fut = Value::NULL;
        unsafe { baml_rt_spawn_closure_typed(w, mh, mp, 0, 0, &raw mut mp_fut) };
        let (w2, _gc_fut) = unsafe { task_await_future(w, mp_fut, false) };
        w = w2;
        w = unsafe { task_sleep_ns(w, 60_000_000_000, false) };
        if !out.is_null() && !unsafe { (*w).has_exception() } {
            unsafe { *out = Value::int(0) };
        }
        w
    }

    unsafe extern "C" fn token_child_body(
        worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        _out: *mut Value,
    ) -> *mut OSWorker {
        TOKEN_CHILD_PARKED.store(true, Ordering::Release);
        let w = unsafe { task_sleep_ns(worker, 60_000_000_000, false) };
        if unsafe { (*w).has_exception() } {
            TOKEN_CHILD_CANCELLED.store(true, Ordering::Release);
        }
        w
    }

    static SHARED_EXT_TOKEN: Mutex<Option<Arc<CancelTokenInner>>> = Mutex::new(None);

    unsafe extern "C" fn token_parent_body(
        worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let w = worker;
        let tok = SHARED_EXT_TOKEN.lock().unwrap().clone().unwrap();
        let cur_task = unsafe { (&*w).ext.current_task.cast::<BexTask>() };
        let cur_gen = unsafe { (*cur_task).generation(Ordering::Acquire) };
        let mut wakes = Vec::new();
        unsafe {
            CancelNode::attach_ext_token(&raw mut (*cur_task).cancel, cur_gen, &tok, &mut wakes);
        }
        let c_clo = unsafe { alloc_rust_task_closure(&mut *w, token_child_body, &[]) };
        let (ch, cp) = value_to_parts(c_clo);
        let mut c_fut = Value::NULL;
        unsafe { baml_rt_spawn_closure_typed(w, ch, cp, 0, 0, &raw mut c_fut) };
        if !out.is_null() {
            unsafe { *out = c_fut };
        }
        w
    }

    unsafe extern "C" fn root_escaped_test(
        worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let mut w = worker;
        let tok = CancelTokenInner::new();
        *SHARED_EXT_TOKEN.lock().unwrap() = Some(Arc::clone(&tok));

        let gp_clo = unsafe { alloc_rust_task_closure(&mut *w, grandparent_body, &[]) };
        unsafe { (&mut *w).set_global(0, gp_clo) };
        let tp_clo = unsafe { alloc_rust_task_closure(&mut *w, token_parent_body, &[]) };
        unsafe { (&mut *w).set_global(1, tp_clo) };

        let (gh, gp) = value_to_parts(unsafe { (&*w).get_global(0) });
        let mut gp_fut = Value::NULL;
        unsafe { baml_rt_spawn_closure_typed(w, gh, gp, 0, 0, &raw mut gp_fut) };
        unsafe { (&mut *w).set_global(2, gp_fut) };

        let (th, tp) = value_to_parts(unsafe { (&*w).get_global(1) });
        let mut tp_fut = Value::NULL;
        unsafe { baml_rt_spawn_closure_typed(w, th, tp, 0, 0, &raw mut tp_fut) };

        let (w2, _c_fut) = unsafe { task_await_future(w, tp_fut, false) };
        w = w2;

        let deadline = Instant::now() + Duration::from_secs(5);
        while (!GRANDCHILD_PARKED.load(Ordering::Acquire)
            || !TOKEN_CHILD_PARKED.load(Ordering::Acquire))
            && Instant::now() < deadline
        {
            w = unsafe { task_sleep_ns(w, 2_000_000, false) };
        }
        w = unsafe { task_sleep_ns(w, 5_000_000, false) };

        let gpfut_now = unsafe { (&*w).get_global(2) };
        let (fh, fp) = value_to_parts(gpfut_now);
        assert_eq!(unsafe { baml_rt_future_cancel(w, fh, fp) }, 1);

        let sched = BexScheduler::from_worker(unsafe { &*w }).unwrap();
        assert!(sched.fire_cancel_token(&tok));

        let deadline = Instant::now() + Duration::from_secs(5);
        while (!GRANDCHILD_CANCELLED.load(Ordering::Acquire)
            || !TOKEN_CHILD_CANCELLED.load(Ordering::Acquire))
            && Instant::now() < deadline
        {
            w = unsafe { task_sleep_ns(w, 2_000_000, false) };
        }

        let gpfut_now = unsafe { (&*w).get_global(2) };
        let (w3, _) = unsafe { task_await_future(w, gpfut_now, false) };
        w = w3;
        unsafe { (*w).clear_exception() };
        for i in 0..3 {
            unsafe { (&mut *w).set_global(i, Value::NULL) };
        }

        assert!(GRANDCHILD_CANCELLED.load(Ordering::Acquire));
        assert!(TOKEN_CHILD_CANCELLED.load(Ordering::Acquire));
        *SHARED_EXT_TOKEN.lock().unwrap() = None;

        if !out.is_null() {
            unsafe { *out = Value::int(1) };
        }
        w
    }

    let rt = Runtime::new(3, StackMaps::empty(), ptr::null());
    let sched = BexScheduler::with_worker_count(Arc::clone(&rt), 4);
    let mut worker = OSWorker::new(rt);

    let res = unsafe { sched.run_rust_root_task(&mut worker, root_escaped_test, ptr::null(), 0) };
    assert!(!worker.has_exception());
    assert_eq!(res.as_int(), Some(1));
    sched.detach();
}

// 5. IoPollerOps + baml_rt_async_await + baml_rt_arm_native_timer_cancellable
#[test]
fn torture_io_poller_ops_async_await_and_native_timer_integration() {
    struct MockPoller {
        /// Runtime, task and generation to wake.
        waiter: Mutex<Option<(usize, *mut BexTask, u32)>>,
        ready: AtomicBool,
        has_waiters: AtomicBool,
        woken_blocking: AtomicBool,
        lock: Mutex<()>,
        cv: Condvar,
    }

    unsafe impl Send for MockPoller {}
    unsafe impl Sync for MockPoller {}

    unsafe extern "C" fn mock_poll_nonblocking(
        state: *mut c_void,
        _wake_cb: IoWakeCallbackFn,
        _sched_ctx: *mut c_void,
    ) -> usize {
        let p = unsafe { &*state.cast::<MockPoller>() };
        if p.ready.load(Ordering::Acquire)
            && let Some((rt, task, task_gen)) = p.waiter.lock().unwrap().take()
        {
            p.has_waiters.store(false, Ordering::Release);
            unsafe { wake_task_from_io(rt as *const Runtime, task, task_gen) };
            return 1;
        }
        0
    }

    unsafe extern "C" fn mock_poll_blocking(
        state: *mut c_void,
        _waker: *mut c_void,
        timeout_ns: u64,
        wake_cb: IoWakeCallbackFn,
        sched_ctx: *mut c_void,
    ) -> usize {
        let p = unsafe { &*state.cast::<MockPoller>() };
        let n = unsafe { mock_poll_nonblocking(state, wake_cb, sched_ctx) };
        if n > 0 {
            return n;
        }
        let guard = p.lock.lock().unwrap();
        if !p.woken_blocking.swap(false, Ordering::AcqRel) && !p.ready.load(Ordering::Acquire) {
            let dur = if timeout_ns == u64::MAX {
                Duration::from_millis(50)
            } else {
                Duration::from_nanos(timeout_ns).min(Duration::from_millis(50))
            };
            let _ = p.cv.wait_timeout(guard, dur).unwrap();
        } else {
            drop(guard);
        }
        unsafe { mock_poll_nonblocking(state, wake_cb, sched_ctx) }
    }

    unsafe extern "C" fn waker_new(state: *mut c_void) -> *mut c_void {
        state
    }

    unsafe extern "C" fn waker_free(_waker: *mut c_void) {}

    unsafe extern "C" fn mock_wake(state: *mut c_void) {
        let p = unsafe { &*state.cast::<MockPoller>() };
        p.woken_blocking.store(true, Ordering::Release);
        let _g = p.lock.lock().unwrap();
        p.cv.notify_all();
    }

    unsafe extern "C" fn mock_has_waiters(state: *mut c_void) -> u8 {
        let p = unsafe { &*state.cast::<MockPoller>() };
        u8::from(p.has_waiters.load(Ordering::Acquire))
    }

    /// Polls the operation whose state is the `MockPoller`: done once it is ready,
    /// otherwise registers the running task as its waiter.
    unsafe extern "C" fn mock_async_poll(
        worker: *mut OSWorker,
        op_ptr: *mut c_void,
        out: *mut Value,
    ) -> u64 {
        let p = unsafe { &*op_ptr.cast::<MockPoller>() };
        if p.ready.swap(false, Ordering::SeqCst) {
            unsafe { *out = Value::int(5) };
            return NATIVE_ASYNC_DONE;
        }
        let w = unsafe { &*worker };
        let task = w.ext.current_task.cast::<BexTask>();
        let task_gen = unsafe { (*task).generation(Ordering::Acquire) };
        let rt = Arc::as_ptr(w.runtime()) as usize;
        *p.waiter.lock().unwrap() = Some((rt, task, task_gen));
        p.has_waiters.store(true, Ordering::Release);
        NATIVE_ASYNC_WAIT
    }

    unsafe extern "C" fn mock_async_drop(_worker: *mut OSWorker, _op_ptr: *mut c_void) {}

    static MOCK_IO_OPS: IoPollerOps = IoPollerOps {
        poll_nonblocking: mock_poll_nonblocking,
        poll_blocking: mock_poll_blocking,
        waker_new,
        waker_free,
        wake: mock_wake,
        has_waiters: mock_has_waiters,
    };

    static MOCK_ASYNC_OPS: NativeAsyncOps = NativeAsyncOps {
        poll: mock_async_poll,
        drop_op: mock_async_drop,
    };

    static NATIVE_TIMER_FIRED: AtomicBool = AtomicBool::new(false);
    NATIVE_TIMER_FIRED.store(false, Ordering::SeqCst);

    unsafe extern "C" fn native_timer_cb(_ctx: *mut c_void) {
        NATIVE_TIMER_FIRED.store(true, Ordering::Release);
    }

    {
        let poller = Arc::new(MockPoller {
            waiter: Mutex::new(None),
            ready: AtomicBool::new(false),
            has_waiters: AtomicBool::new(false),
            woken_blocking: AtomicBool::new(false),
            lock: Mutex::new(()),
            cv: Condvar::new(),
        });

        static POLLER_PTR: AtomicUsize = AtomicUsize::new(0);
        POLLER_PTR.store(Arc::as_ptr(&poller) as usize, Ordering::Release);

        unsafe extern "C" fn root_io_test(
            worker: *mut OSWorker,
            _args: *const Value,
            _argc: usize,
            out: *mut Value,
        ) -> *mut OSWorker {
            let mut w = worker;
            let p_ptr = POLLER_PTR.load(Ordering::Acquire) as *mut c_void;

            // 1. Arm a native timer via `baml_rt_arm_native_timer_cancellable` (5 ms).
            let handle = unsafe {
                baml_rt_arm_native_timer_cancellable(
                    w,
                    ptr::null(),
                    monotonic_now_ns() + 5_000_000,
                    native_timer_cb,
                    ptr::null_mut(),
                )
            };
            assert_ne!(handle, 0);

            // 2. The timer fires while the task sleeps.
            w = unsafe { task_sleep_ns(w, 10_000_000, false) };
            assert!(NATIVE_TIMER_FIRED.load(Ordering::Acquire));

            // 3. `baml_rt_async_await` is woken by external I/O readiness via `IoPollerOps`.
            let p_addr = p_ptr as usize;
            let notifier = thread::spawn(move || {
                thread::sleep(Duration::from_millis(8));
                let p = unsafe { &*(p_addr as *const MockPoller) };
                p.ready.store(true, Ordering::SeqCst);
                unsafe { mock_wake(p_addr as *mut c_void) };
            });

            let (w2, res) = unsafe { task_async_await(w, p_ptr, false) };
            w = w2;
            notifier.join().unwrap();
            assert_eq!(res.as_int(), Some(5));

            if !out.is_null() {
                unsafe { *out = Value::int(77) };
            }
            w
        }

        let rt = Runtime::new(1, StackMaps::empty(), ptr::null());
        let sched = BexScheduler::with_worker_count(Arc::clone(&rt), 2);
        unsafe {
            register_native_async_ops(&raw const MOCK_ASYNC_OPS);
            // The process-wide poller keeps its state forever.
            assert!(register_io_poller_raw(
                &raw const MOCK_IO_OPS,
                Arc::into_raw(Arc::clone(&poller))
                    .cast::<c_void>()
                    .cast_mut(),
            ));
        }
        let mut worker = OSWorker::new(rt);

        let res = unsafe { sched.run_rust_root_task(&mut worker, root_io_test, ptr::null(), 0) };
        assert!(!worker.has_exception());
        assert_eq!(res.as_int(), Some(77));
        sched.detach();
    }

    let _ = (value_as_raw_ptr, future_status, value_as_future);
}

#[test]
fn nb66_nb75_panicking_native_future_completes_without_killing_worker() {
    static SURVIVOR_DONE: AtomicU32 = AtomicU32::new(0);
    SURVIVOR_DONE.store(0, Ordering::SeqCst);

    struct PanicOnDrop(bool);
    impl Future for PanicOnDrop {
        type Output = ();
        fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<()> {
            if self.0 {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        }
    }
    impl Drop for PanicOnDrop {
        fn drop(&mut self) {
            panic!("intentional NativeFutureTask Drop panic");
        }
    }

    unsafe extern "C" fn root_panic_nf_test(
        worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let mut w = worker;
        let sched = BexScheduler::from_worker(unsafe { &*w }).unwrap();

        let h_poll_panic = sched.spawn_native_future_ref(async {
            panic!("intentional NativeFutureTask poll panic");
        });
        let h_ready_drop_panic = sched.spawn_native_future_ref(PanicOnDrop(true));
        let h_cancel_drop_panic = sched.spawn_native_future_ref(PanicOnDrop(false));

        w = unsafe { task_sleep_ns(w, 5_000_000, false) };
        h_cancel_drop_panic.cancel();

        let mut survivors = Vec::new();
        for _ in 0..8 {
            survivors.push(sched.spawn_native_future_ref(async {
                SURVIVOR_DONE.fetch_add(1, Ordering::SeqCst);
            }));
        }

        let deadline = Instant::now() + Duration::from_secs(5);
        while (!h_poll_panic.is_completed()
            || !h_ready_drop_panic.is_completed()
            || !h_cancel_drop_panic.is_completed()
            || SURVIVOR_DONE.load(Ordering::SeqCst) < 8)
            && Instant::now() < deadline
        {
            w = unsafe { task_sleep_ns(w, 2_000_000, false) };
        }

        assert!(
            h_poll_panic.is_completed(),
            "panicking poll NativeFutureTask must transition to NF_COMPLETED"
        );
        assert!(
            h_ready_drop_panic.is_completed(),
            "panicking Drop NativeFutureTask must transition to NF_COMPLETED"
        );
        assert!(
            h_cancel_drop_panic.is_completed(),
            "panicking cancelled Drop NativeFutureTask must transition to NF_COMPLETED"
        );
        assert_eq!(SURVIVOR_DONE.load(Ordering::SeqCst), 8);
        for h in &survivors {
            assert!(h.is_completed());
        }

        if !out.is_null() {
            unsafe { *out = Value::int(66) };
        }
        w
    }

    let rt = Runtime::new(0, StackMaps::empty(), ptr::null());
    let sched = BexScheduler::with_worker_count(Arc::clone(&rt), 1);
    let mut worker = OSWorker::new(rt);
    let res = unsafe { sched.run_rust_root_task(&mut worker, root_panic_nf_test, ptr::null(), 0) };
    assert!(!worker.has_exception());
    assert_eq!(res.as_int(), Some(66));
    sched.detach();
}
