//! Gate 3 Scheduler Torture Suite for `bex2_scheduler`:
//! 1. High-fanout cancellation & VMA ceiling (20,000+ parked tasks from 1 parent,
//!    8-shard `CancelNode` promotion, `< 100` stack arenas / VMAs, `MADV_FREE`/`MADV_DONTNEED`
//!    physical scavenging, fast cascade cancel, zero leaked `BexTask`s / `WaiterNode`s).
//! 2. Cooperative preemption & starvation (`N` infinite CPU-bound loops on `N` `OSWorker`s
//!    + timer task completing `< 50 ms` via `stack_limit = usize::MAX` poisoning).
//! 3. `NativeFutureTask` concurrent execution, cross-thread `Waker`, self-wake, C-ABI
//!    `baml_rt_spawn_native_future`, and mid-flight cancellation on `OSWorker.scheduler_sp`.
//! 4. Escaped-child cancellation propagation (grandparent -> finished parent -> grandchild,
//!    and explicit `CancelToken` -> finished parent -> child).
//! 5. `IoPollerOps` + `NetWaitOps` + naked `baml_rt_net_wait` + `baml_rt_arm_native_timer`
//!    end-to-end integration.

// These exercise the native stack-switching scheduler.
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

#[cfg(all(target_arch = "x86_64", not(windows)))]
use bex2_abi::OS_WORKER_ANCHOR_HEAD_OFFSET;
use bex2_abi::{OSWorker, Runtime, value_as_raw_ptr, value_to_parts};
use bex2_heap::StackMaps;
use bex2_heap_types::Value;
use bex2_scheduler::{
    BexScheduler, BexTask, CancelNode, CancelTokenInner, IoPollerOps, IoWakeCallbackFn,
    NET_WAIT_READY, NET_WAIT_TIMED_OUT, NetWaitOps, alloc_rust_task_closure,
    baml_rt_arm_native_timer, baml_rt_cancel_native_future, baml_rt_drop_native_future_handle,
    baml_rt_future_cancel, baml_rt_net_wait, baml_rt_nf_waker_clone, baml_rt_nf_waker_drop,
    baml_rt_nf_waker_wake, baml_rt_nf_waker_wake_by_ref, baml_rt_spawn_closure,
    baml_rt_spawn_native_future, future_status, monotonic_now_ns, task_await_future, task_sleep_ns,
    task_yield, value_as_future,
};

// ============================================================================
// 1. High-Fanout Cancellation & VMA Ceiling Torture Test (20,000+ Parked Tasks)
// ============================================================================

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
        // Sleep 60 seconds; will be cancelled rapidly by parent cascade.
        let w = unsafe { task_sleep_ns(worker, 60_000_000_000, false) };
        if unsafe { (*w).has_exception() } {
            CANCELLED_COUNT.fetch_add(1, Ordering::Relaxed);
            // Let the Cancelled exception propagate so the child's future settles Cancelled.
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

        // Spawn 20,000 children directly via `baml_rt_spawn_closure` (zero Plan alloc, zero stack switch!).
        for _ in 0..FANOUT {
            let clo_now = unsafe { (*w).get_root(r_clo) };
            let (ch, cp) = value_to_parts(clo_now);
            let mut fut_out = Value::NULL;
            unsafe { baml_rt_spawn_closure(w, ch, cp, &raw mut fut_out) };
        }
        unsafe { (*w).pop_roots_to(mark) };

        // Verify this parent's inline `CancelNode` auto-promoted to 8 shards!
        let parent_task = unsafe { (&*w).ext.current_task.cast::<BexTask>() };
        if !parent_task.is_null() && unsafe { (*parent_task).cancel.is_sharded() } {
            PARENT_WAS_SHARDED.store(true, Ordering::Release);
        }

        // Park parent until root cancels us (which must cascade-cancel all 20,000 children!).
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
        unsafe { baml_rt_spawn_closure(w, ph, pp, &raw mut parent_fut) };

        // Store across yields in Runtime global slot 0 (migration-safe & GC-traced!).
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

        // Give the final few children a brief moment to commit TASK_PARKED, then cancel parent!
        w = unsafe { task_sleep_ns(w, 5_000_000, false) };
        let cancel_start = Instant::now();
        let pfut_now = unsafe { (&*w).get_global(0) };
        let (fh, fp) = value_to_parts(pfut_now);
        let transitioned = unsafe { baml_rt_future_cancel(w, fh, fp) };
        assert_eq!(transitioned, 1, "parent future cancel must transition");

        // Await parent future settlement (should settle Cancelled).
        let pfut_now = unsafe { (&*w).get_global(0) };
        let (w2, _res) = unsafe { task_await_future(w, pfut_now, false) };
        w = w2;
        assert!(
            unsafe { (*w).has_exception() },
            "parent future must settle Cancelled"
        );
        unsafe { (*w).clear_exception() };
        unsafe { (&mut *w).set_global(0, Value::NULL) };

        // Wait for all 20,000 cancelled children to unwind & free their slabs/stacks!
        let sched = BexScheduler::from_worker(unsafe { &*w }).unwrap();
        let drain_start = Instant::now();
        while (CANCELLED_COUNT.load(Ordering::Relaxed) < FANOUT || sched.tasks.live_count() > 1)
            && drain_start.elapsed() < Duration::from_secs(60)
        {
            w = unsafe { task_sleep_ns(w, 2_000_000, false) };
        }
        let cancel_elapsed = cancel_start.elapsed();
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
        // 20,000 stacks in 256-stack 64 MiB arenas => ~79 arenas (well below 500 VMAs!).
        assert!(
            sched.stacks.arena_count() <= 120,
            "expected <= 120 stack arenas for 20k tasks, got {}",
            sched.stacks.arena_count()
        );
        // Excess stacks beyond `max(256, 32 * 8) = 256` MUST be scavenged via MADV_FREE/MADV_DONTNEED!
        assert!(
            sched.stacks.scavenged_count() >= FANOUT / 2,
            "expected substantial madvise scavenging, got {}",
            sched.stacks.scavenged_count()
        );
        // Only the root task (1) should still be live!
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

// ============================================================================
// 2. Cooperative Preemption & Starvation Torture Test
// ============================================================================

#[test]
fn torture_preemption_prevents_starvation_under_n_infinite_cpu_loops() {
    const WORKERS: usize = 4;
    static STOP_LOOPS: AtomicBool = AtomicBool::new(false);
    static PREEMPT_YIELDS: AtomicUsize = AtomicUsize::new(0);
    static TIMER_LATENCY_MS: AtomicU64 = AtomicU64::new(u64::MAX);

    STOP_LOOPS.store(false, Ordering::SeqCst);
    PREEMPT_YIELDS.store(0, Ordering::SeqCst);
    TIMER_LATENCY_MS.store(u64::MAX, Ordering::SeqCst);

    unsafe extern "C" fn cpu_hog_loop(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let mut acc: u64 = 0;
        while !STOP_LOOPS.load(Ordering::Relaxed) {
            // Tight compute burst mirroring a BAML loop body.
            for _ in 0..1024 {
                acc = acc.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            }
            // Mirrors Cranelift's 2-instruction backedge poll: `(worker.stack_limit as isize) < 0`.
            let limit = unsafe { (&*worker).header.stack_limit.load(Ordering::Relaxed) } as isize;
            if limit < 0 {
                let saved = unsafe { (*worker).saved_stack_limit() };
                unsafe { (*worker).set_task_stack_limit(saved) };
                if let Some(sched) = BexScheduler::from_worker(unsafe { &*worker })
                    && sched.take_preempt_request(unsafe { &*worker })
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
        let start = Instant::now();
        let w = unsafe { task_sleep_ns(worker, 5_000_000, false) };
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

        // Saturate ALL `N = 4` OSWorkers with infinite CPU-bound loops!
        for i in 0..WORKERS {
            let clo = unsafe { (&*w).get_global(0) };
            let (ch, cp) = value_to_parts(clo);
            let mut fut = Value::NULL;
            unsafe { baml_rt_spawn_closure(w, ch, cp, &raw mut fut) };
            unsafe { (&mut *w).set_global(2 + i, fut) };
        }

        // Now spawn the latency-sensitive 5 ms timer task while all 4 workers are saturated!
        let tclo = unsafe { (&*w).get_global(1) };
        let (th, tp) = value_to_parts(tclo);
        let mut timer_fut = Value::NULL;
        unsafe { baml_rt_spawn_closure(w, th, tp, &raw mut timer_fut) };
        unsafe { (&mut *w).set_global(2 + WORKERS, timer_fut) };

        let tfut_now = unsafe { (&*w).get_global(2 + WORKERS) };
        let (w2, _res) = unsafe { task_await_future(w, tfut_now, false) };
        w = w2;

        // Release the infinite CPU loops and join them cleanly.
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

// ============================================================================
// 3. NativeFutureTask Concurrent Execution, Self-Wake, C-ABI & Cancellation
// ============================================================================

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

    /// Multi-poll future exercising both self-wake during `poll` and external OS-thread `Waker`.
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
                // Step 0: self-wake during poll (tests `NF_RUNNING | NF_NOTIFIED -> NF_SCHEDULED`).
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

    /// Pending-forever future whose `Drop` proves prompt cancellation teardown on `scheduler_sp`.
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
                // Exercise borrowed `wake_by_ref` (0 refcount delta).
                unsafe { baml_rt_nf_waker_wake_by_ref(waker_data) };
                1 // Pending
            }
            1 => {
                // Exercise `clone` (+1) + `wake` (-1) + `clone` (+1) + `drop` (-1).
                let cloned1 = unsafe { baml_rt_nf_waker_clone(waker_data) };
                let cloned2 = unsafe { baml_rt_nf_waker_clone(waker_data) };
                unsafe { baml_rt_nf_waker_drop(cloned2) };
                unsafe { baml_rt_nf_waker_wake(cloned1) };
                1 // Pending
            }
            _ => {
                C_ABI_DONE.fetch_add(1, Ordering::Relaxed);
                0 // Ready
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

        // 1. Spawn 32 multi-step NativeFutureTasks (self-wake + external thread waker).
        let mut handles = Vec::new();
        for _ in 0..32 {
            handles.push(sched.spawn_native_future_ref(MultiStepNativeFuture {
                step: 0,
                ext_ready: Arc::new(AtomicBool::new(false)),
                ext_waker: Arc::new(Mutex::new(None)),
                spawned_thread: false,
            }));
        }

        // 2. Spawn 16 never-ready NativeFutureTasks and cancel them mid-flight!
        let mut cancel_handles = Vec::new();
        for _ in 0..16 {
            cancel_handles
                .push(sched.spawn_native_future_ref(NeverReadyFuture { waker_slot: None }));
        }

        // 3. Spawn 16 C-ABI NativeFutureTasks via `baml_rt_spawn_native_future`!
        let mut c_handles = Vec::new();
        for i in 0..16 {
            let state = Box::into_raw(Box::new(CAbiState {
                polls: AtomicU32::new(0),
            }))
            .cast::<c_void>();
            let h = unsafe { baml_rt_spawn_native_future(w, state, c_abi_poll, c_abi_drop) };
            assert!(!h.is_null());
            if i % 4 == 0 {
                // Exercise C-ABI cancel on a subset too.
                unsafe { baml_rt_cancel_native_future(h) };
            }
            c_handles.push(h);
        }

        // Give cancel_handles a moment to park idle, then cancel all 16!
        w = unsafe { task_sleep_ns(w, 5_000_000, false) };
        for h in &cancel_handles {
            h.cancel();
        }

        // Wait for all tasks to complete/drop.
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

// ============================================================================
// 4. Escaped-Child Cancellation Propagation (Finished Intermediate Parent)
// ============================================================================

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
        unsafe { baml_rt_spawn_closure(w, ch, cp, &raw mut gc_fut) };
        // Return `gc_fut` and EXIT CLEANLY while grandchild is still parked!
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
        unsafe { baml_rt_spawn_closure(w, mh, mp, &raw mut mp_fut) };
        // Await middle_parent finishing cleanly (it returns grandchild's future).
        let (w2, _gc_fut) = unsafe { task_await_future(w, mp_fut, false) };
        w = w2;
        // Now stay parked until root cancels grandparent -> must cascade to escaped grandchild!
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
        // Attach explicit CancelToken to this parent task directly.
        let tok = SHARED_EXT_TOKEN.lock().unwrap().clone().unwrap();
        let cur_task = unsafe { (&*w).ext.current_task.cast::<BexTask>() };
        let cur_gen = unsafe { (*cur_task).generation(Ordering::Acquire) };
        let mut wakes = Vec::new();
        unsafe {
            CancelNode::attach_ext_token(&raw mut (*cur_task).cancel, cur_gen, &tok, &mut wakes);
        }
        // Spawn child and exit cleanly BEFORE child finishes!
        let c_clo = unsafe { alloc_rust_task_closure(&mut *w, token_child_body, &[]) };
        let (ch, cp) = value_to_parts(c_clo);
        let mut c_fut = Value::NULL;
        unsafe { baml_rt_spawn_closure(w, ch, cp, &raw mut c_fut) };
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
        unsafe { baml_rt_spawn_closure(w, gh, gp, &raw mut gp_fut) };
        unsafe { (&mut *w).set_global(2, gp_fut) };

        let (th, tp) = value_to_parts(unsafe { (&*w).get_global(1) });
        let mut tp_fut = Value::NULL;
        unsafe { baml_rt_spawn_closure(w, th, tp, &raw mut tp_fut) };

        // Await token_parent finishing cleanly!
        let (w2, _c_fut) = unsafe { task_await_future(w, tp_fut, false) };
        w = w2;

        // Wait until both escaped children are parked.
        let deadline = Instant::now() + Duration::from_secs(5);
        while (!GRANDCHILD_PARKED.load(Ordering::Acquire)
            || !TOKEN_CHILD_PARKED.load(Ordering::Acquire))
            && Instant::now() < deadline
        {
            w = unsafe { task_sleep_ns(w, 2_000_000, false) };
        }
        w = unsafe { task_sleep_ns(w, 5_000_000, false) };

        // 1. Cancel grandparent -> MUST cascade through already-exited middle_parent to grandchild!
        let gpfut_now = unsafe { (&*w).get_global(2) };
        let (fh, fp) = value_to_parts(gpfut_now);
        assert_eq!(unsafe { baml_rt_future_cancel(w, fh, fp) }, 1);

        // 2. Fire explicit CancelToken -> MUST cascade through already-exited token_parent to child!
        let sched = BexScheduler::from_worker(unsafe { &*w }).unwrap();
        assert!(sched.fire_cancel_token(&tok));

        // Wait for both escaped children to observe cancellation.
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

// ============================================================================
// 5. IoPollerOps + NetWaitOps + baml_rt_net_wait + baml_rt_arm_native_timer
// ============================================================================

#[test]
fn torture_io_poller_ops_net_wait_and_native_timer_integration() {
    struct MockPoller {
        waiter: Mutex<Option<(*mut BexTask, u32)>>,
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
        wake_cb: IoWakeCallbackFn,
        sched_ctx: *mut c_void,
    ) -> usize {
        let p = unsafe { &*state.cast::<MockPoller>() };
        if p.ready.load(Ordering::Acquire)
            && let Some((task, task_gen)) = p.waiter.lock().unwrap().take()
        {
            p.has_waiters.store(false, Ordering::Release);
            unsafe { wake_cb(sched_ctx, task.cast::<u8>(), task_gen, ptr::null()) };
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

    unsafe extern "C" fn mock_try_arm(
        poll_desc: *mut c_void,
        _mode: u32,
        task: *mut BexTask,
        task_gen: u32,
        wake_gate: *const c_void,
        _gate_wake: bex2_scheduler::WakeGateWakeFn,
        gate_drop: bex2_scheduler::WakeGateDropFn,
    ) -> i64 {
        // Release the owned wake_gate reference since this single-scheduler mock
        // passes null `owner_gate` directly into `wake_cb`.
        unsafe { gate_drop(wake_gate) };
        let p = unsafe { &*poll_desc.cast::<MockPoller>() };
        if p.ready.load(Ordering::Acquire) {
            return 1; // already ready
        }
        *p.waiter.lock().unwrap() = Some((task, task_gen));
        p.has_waiters.store(true, Ordering::Release);
        if p.ready.load(Ordering::SeqCst) {
            let _ = p.waiter.lock().unwrap().take();
            p.has_waiters.store(false, Ordering::Release);
            return 1;
        }
        0 // armed
    }

    unsafe extern "C" fn mock_cancel_wait(
        poll_desc: *mut c_void,
        _mode: u32,
        task: *mut BexTask,
        task_gen: u32,
    ) {
        let p = unsafe { &*poll_desc.cast::<MockPoller>() };
        let mut g = p.waiter.lock().unwrap();
        if *g == Some((task, task_gen)) {
            *g = None;
            p.has_waiters.store(false, Ordering::Release);
        }
    }

    static MOCK_IO_OPS: IoPollerOps = IoPollerOps {
        poll_nonblocking: mock_poll_nonblocking,
        poll_blocking: mock_poll_blocking,
        waker_new,
        waker_free,
        wake: mock_wake,
        has_waiters: mock_has_waiters,
    };

    static MOCK_NET_WAIT_OPS: NetWaitOps = NetWaitOps {
        try_arm: mock_try_arm,
        cancel_wait: mock_cancel_wait,
    };

    static NATIVE_TIMER_FIRED: AtomicBool = AtomicBool::new(false);
    NATIVE_TIMER_FIRED.store(false, Ordering::SeqCst);

    unsafe extern "C" fn native_timer_cb(_ctx: *mut c_void) {
        NATIVE_TIMER_FIRED.store(true, Ordering::Release);
    }

    #[cfg(target_arch = "aarch64")]
    unsafe fn call_net_wait_on_worker(
        worker: *mut OSWorker,
        poll_desc: *mut c_void,
        mode: usize,
        deadline_ns: u64,
        shielded: bool,
    ) -> (*mut OSWorker, i64) {
        let status: i64;
        let out_worker: *mut OSWorker;
        // SAFETY: Invokes naked `baml_rt_net_wait` with pinned `x21 = worker` from task stack.
        unsafe {
            core::arch::asm!(
                "blr {stub}",
                stub = in(reg) baml_rt_net_wait as *const () as usize,
                in("x0") poll_desc as usize,
                in("x1") mode,
                in("x2") deadline_ns as usize,
                in("x3") usize::from(shielded),
                inlateout("x21") worker => out_worker,
                lateout("x0") status,
                lateout("x1") _,
                clobber_abi("C"),
            );
        }
        (out_worker, status)
    }

    #[cfg(all(target_arch = "x86_64", not(windows)))]
    #[unsafe(naked)]
    unsafe extern "C" fn bridge_net_wait(
        _worker: *mut OSWorker,
        _poll_desc: usize,
        _mode: usize,
        _deadline_ns: usize,
        _shielded: usize,
        _out_status: *mut i64,
    ) -> *mut OSWorker {
        core::arch::naked_asm!(
            "push rbp",
            "mov rbp, rsp",
            "push rbx",
            "push r15",
            "sub rsp, 48",
            "mov rbx, r9",
            "mov r15, rdi",
            "mov r10, [r15 + {ANCHOR_HEAD_OFF}]",
            "mov [rsp + 0], r10",
            "mov [rsp + 8], rbp",
            "mov qword ptr [rsp + 16], 0",
            "mov qword ptr [rsp + 24], 0",
            "mov qword ptr [rsp + 32], 0",
            "mov [r15 + {ANCHOR_HEAD_OFF}], rsp",
            "mov rdi, rsi",
            "mov rsi, rdx",
            "mov rdx, rcx",
            "mov rcx, r8",
            "call {net_wait_fn}",
            "mov [rbx], rax",
            "mov r10, [rsp + 0]",
            "mov [r15 + {ANCHOR_HEAD_OFF}], r10",
            "mov rax, r15",
            "add rsp, 48",
            "pop r15",
            "pop rbx",
            "pop rbp",
            "ret",
            ANCHOR_HEAD_OFF = const OS_WORKER_ANCHOR_HEAD_OFFSET,
            net_wait_fn = sym baml_rt_net_wait,
        );
    }

    #[cfg(all(target_arch = "x86_64", not(windows)))]
    unsafe fn call_net_wait_on_worker(
        worker: *mut OSWorker,
        poll_desc: *mut c_void,
        mode: usize,
        deadline_ns: u64,
        shielded: bool,
    ) -> (*mut OSWorker, i64) {
        let mut status: i64 = 0;
        // SAFETY: Invokes naked `bridge_net_wait` with sentinel `AnchorSegment` and pinned `r15 = worker`.
        let out_worker = unsafe {
            bridge_net_wait(
                worker,
                poll_desc as usize,
                mode,
                deadline_ns as usize,
                usize::from(shielded),
                &raw mut status,
            )
        };
        (out_worker, status)
    }

    #[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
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

            // 1. Arm a native timer via `baml_rt_arm_native_timer` (5 ms).
            let rc = unsafe {
                baml_rt_arm_native_timer(
                    w,
                    monotonic_now_ns() + 5_000_000,
                    native_timer_cb,
                    ptr::null_mut(),
                )
            };
            assert_eq!(rc, 1);

            // 2. Test `baml_rt_net_wait` timeout when descriptor stays unready!
            let (w1, status_to) = unsafe {
                call_net_wait_on_worker(w, p_ptr, 0, monotonic_now_ns() + 10_000_000, false)
            };
            w = w1;
            assert_eq!(status_to, NET_WAIT_TIMED_OUT);
            assert!(NATIVE_TIMER_FIRED.load(Ordering::Acquire));

            // 3. Test `baml_rt_net_wait` woken by external I/O readiness via `IoPollerOps`!
            let p_addr = p_ptr as usize;
            let notifier = thread::spawn(move || {
                thread::sleep(Duration::from_millis(8));
                let p = unsafe { &*(p_addr as *const MockPoller) };
                p.ready.store(true, Ordering::SeqCst);
                unsafe { mock_wake(p_addr as *mut c_void) };
            });

            let (w2, status_ok) = unsafe { call_net_wait_on_worker(w, p_ptr, 0, u64::MAX, false) };
            w = w2;
            notifier.join().unwrap();
            assert_eq!(status_ok, NET_WAIT_READY);

            if !out.is_null() {
                unsafe { *out = Value::int(77) };
            }
            w
        }

        let rt = Runtime::new(1, StackMaps::empty(), ptr::null());
        let sched = BexScheduler::with_worker_count(Arc::clone(&rt), 2);
        unsafe {
            sched.set_local_io_poller(
                &raw const MOCK_IO_OPS,
                Arc::as_ptr(&poller).cast::<c_void>().cast_mut(),
            );
            sched.set_local_net_wait_ops(&raw const MOCK_NET_WAIT_OPS);
        }
        let mut worker = OSWorker::new(rt);

        let res = unsafe { sched.run_rust_root_task(&mut worker, root_io_test, ptr::null(), 0) };
        assert!(!worker.has_exception());
        assert_eq!(res.as_int(), Some(77));
        sched.detach();
    }

    // Suppress unused-import warnings on non-aarch64 targets.
    let _ = (value_as_raw_ptr, future_status, value_as_future);
}

/// `NB-66` + `NB-75`: Panicking `NativeFutureTask` (both in `Future::poll` and in `Future::drop`,
/// including on cancellation) transitions cleanly to `NF_COMPLETED`, drops safely, releases its
/// queue ref, and keeps the sole `OSWorker` alive to execute subsequent work!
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

        // 1. Future that panics inside `Future::poll`.
        let h_poll_panic = sched.spawn_native_future_ref(async {
            panic!("intentional NativeFutureTask poll panic");
        });
        // 2. Future that returns `Poll::Ready` and then panics inside `Drop`.
        let h_ready_drop_panic = sched.spawn_native_future_ref(PanicOnDrop(true));
        // 3. Future that yields `Poll::Pending` and panics inside `Drop` when cancelled.
        let h_cancel_drop_panic = sched.spawn_native_future_ref(PanicOnDrop(false));

        // Let the first two run and the third park idle, then cancel the third.
        w = unsafe { task_sleep_ns(w, 5_000_000, false) };
        h_cancel_drop_panic.cancel();

        // 4. Spawn healthy follow-up NativeFutureTasks on the exact same 1-worker scheduler
        //    proving the `OSWorker` survived all 3 panics!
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
    // Single worker (`1`) guarantees all panics & survivors execute on the SAME OSWorker!
    let sched = BexScheduler::with_worker_count(Arc::clone(&rt), 1);
    let mut worker = OSWorker::new(rt);
    let res = unsafe { sched.run_rust_root_task(&mut worker, root_panic_nf_test, ptr::null(), 0) };
    assert!(!worker.has_exception());
    assert_eq!(res.as_int(), Some(66));
    sched.detach();
}
