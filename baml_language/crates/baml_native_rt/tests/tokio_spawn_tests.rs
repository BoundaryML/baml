//! Gate 3 Torture Test: User BAML `rust function` `.tokio_spawn(..)` interop +
//! drop-abort cancellation running inside `BexScheduler` via naked `baml_rt_async_await`
//! (on `OSWorker.scheduler_sp`, zero Rust frames on `BexTaskStack`)!

#![cfg(all(
    feature = "tokio",
    any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))
))]
#![allow(unsafe_code, clippy::items_after_statements)]

extern crate bex2_runtime;

use std::{
    ffi::c_void,
    ptr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use baml_native_rt::{__glue, AsyncCx, BamlCtx, tokio_spawn, tokio_spawn_blocking};
use bex2_abi::{OSWorker, Runtime, value_from_parts, value_to_parts};
use bex2_heap::StackMaps;
use bex2_heap_types::{FUTURE_CANCELLED, Value};
use bex2_scheduler::{
    BexScheduler, alloc_rust_task_closure, baml_rt_async_await, baml_rt_future_cancel,
    baml_rt_spawn_closure, future_status, task_await_future, task_sleep_ns, value_as_future,
};

#[cfg(target_arch = "aarch64")]
unsafe fn call_async_await_on_worker(
    worker: *mut OSWorker,
    op_ptr: *mut c_void,
    shielded: bool,
) -> (*mut OSWorker, Value) {
    let hdr: u64;
    let pay: u64;
    let out_worker: *mut OSWorker;
    unsafe {
        core::arch::asm!(
            "blr {stub}",
            stub = in(reg) baml_rt_async_await as *const () as usize,
            in("x0") op_ptr as usize,
            in("x1") usize::from(shielded),
            inlateout("x21") worker => out_worker,
            lateout("x0") hdr,
            lateout("x1") pay,
            clobber_abi("C"),
        );
    }
    (out_worker, value_from_parts(hdr, pay))
}

#[cfg(all(unix, target_arch = "x86_64"))]
unsafe fn call_async_await_on_worker(
    worker: *mut OSWorker,
    op_ptr: *mut c_void,
    shielded: bool,
) -> (*mut OSWorker, Value) {
    let hdr: u64;
    let pay: u64;
    let out_worker: *mut OSWorker;
    unsafe {
        core::arch::asm!(
            "call {stub}",
            stub = in(reg) baml_rt_async_await as *const () as usize,
            in("rdi") op_ptr as usize,
            in("rsi") usize::from(shielded),
            inlateout("r15") worker => out_worker,
            lateout("rax") hdr,
            lateout("rdx") pay,
            clobber_abi("sysv64"),
        );
    }
    (out_worker, value_from_parts(hdr, pay))
}

/// Tests BOTH:
/// 1. User `//rust:async` function calling `baml_native_rt::tokio_spawn(..)` and
///    `AsyncScope::tokio_spawn(..)` + `tokio_spawn_blocking(..)` via `baml_rt_async_await`
///    inside `BexScheduler`.
/// 2. Mid-flight BAML `Future.cancel()` dropping the `NativeAsyncOp` on `OSWorker.scheduler_sp`
///    and propagating drop-abort cancellation into the spawned Tokio task!
#[test]
fn user_rust_function_tokio_spawn_interop_and_drop_abort_cancellation() {
    static TOKIO_STARTED: AtomicBool = AtomicBool::new(false);
    static TOKIO_ABORTED: AtomicBool = AtomicBool::new(false);
    TOKIO_STARTED.store(false, Ordering::SeqCst);
    TOKIO_ABORTED.store(false, Ordering::SeqCst);

    // Part 1: User `//rust:allow_object_writes + //rust:async` function invoking `cx.tokio_spawn(..)`
    // AND `tokio_spawn_blocking(..)` and allocating a GC string return value.
    async fn user_tokio_compute(cx: &mut AsyncCx<'_>) -> String {
        let a = cx
            .tokio_spawn(async {
                tokio::time::sleep(Duration::from_millis(8)).await;
                21_i64
            })
            .await;
        let b = tokio_spawn_blocking(|| 21_i64).await;
        let label = cx.with_gc(|gc| gc.alloc_async("sum=".to_string()));
        cx.with_gc(|gc| format!("{}{}", gc.str(&label), a + b))
    }

    // Part 2: User `//rust:async` function spawning an infinite Tokio task with a Drop guard.
    async fn user_cancellable_tokio_op() -> i64 {
        struct AbortGuard;
        impl Drop for AbortGuard {
            fn drop(&mut self) {
                TOKIO_ABORTED.store(true, Ordering::SeqCst);
            }
        }
        tokio_spawn(async move {
            let _guard = AbortGuard;
            TOKIO_STARTED.store(true, Ordering::SeqCst);
            std::future::pending::<i64>().await
        })
        .await
    }

    unsafe extern "C" fn cancellable_child_task(
        worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let op = unsafe {
            __glue::spawn_owned_async(worker.cast::<BamlCtx>(), user_cancellable_tokio_op())
        };
        let (w_next, val) = unsafe { call_async_await_on_worker(worker, op, false) };
        if !out.is_null() && !unsafe { (*w_next).has_exception() } {
            unsafe { *out = val };
        }
        w_next
    }

    unsafe extern "C" fn root_driver(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        // 1. Run `AsyncCx::tokio_spawn` + `tokio_spawn_blocking` via `baml_rt_async_await`.
        let op = unsafe {
            __glue::spawn_gc_async(worker.cast::<BamlCtx>(), |mut cx| async move {
                let s = user_tokio_compute(&mut cx).await;
                let root = cx.with_gc(|gc| gc.alloc_async(s));
                Ok::<_, std::convert::Infallible>(root)
            })
        };
        let (w1, val1) = unsafe { call_async_await_on_worker(worker, op, false) };
        worker = w1;
        assert!(!unsafe { (*worker).has_exception() });
        let text = unsafe { bex2_heap::read_string_str(val1) };
        assert_eq!(text, Some("sum=42"));

        // 2. Spawn child running an infinite `tokio_spawn(..)`, wait for Tokio task to start,
        //    cancel the BAML `Future`, and verify `TokioTask::drop` aborts the Tokio task!
        let child_clo =
            unsafe { alloc_rust_task_closure(&mut *worker, cancellable_child_task, &[]) };
        let (ch, cp) = value_to_parts(child_clo);
        let mut child_fut = Value::NULL;
        unsafe { baml_rt_spawn_closure(worker, ch, cp, &raw mut child_fut) };
        unsafe { (&mut *worker).set_global(0, child_fut) };

        let deadline = Instant::now() + Duration::from_secs(3);
        while !TOKIO_STARTED.load(Ordering::SeqCst) {
            assert!(
                Instant::now() < deadline,
                "spawned Tokio task did not start"
            );
            worker = unsafe { task_sleep_ns(worker, 2_000_000, false) };
        }

        let live_fut = unsafe { (&*worker).get_global(0) };
        let (fh, fp) = value_to_parts(live_fut);
        let transitioned = unsafe { baml_rt_future_cancel(worker, fh, fp) };
        assert_eq!(transitioned, 1);

        // Wait for `TokioTask::drop` -> `JoinHandle::abort()` -> `AbortGuard::drop`!
        let abort_deadline = Instant::now() + Duration::from_secs(3);
        while !TOKIO_ABORTED.load(Ordering::SeqCst) {
            assert!(
                Instant::now() < abort_deadline,
                "cancelling BAML future did not drop-abort TokioTask!"
            );
            worker = unsafe { task_sleep_ns(worker, 2_000_000, false) };
        }

        // Await child future and verify it settled as `FUTURE_CANCELLED`.
        let live_fut2 = unsafe { (&*worker).get_global(0) };
        let (w2, _res) = unsafe { task_await_future(worker, live_fut2, false) };
        worker = w2;
        assert!(unsafe { (*worker).has_exception() });
        unsafe { (*worker).clear_exception() };

        let live_fut3 = unsafe { (&*worker).get_global(0) };
        let fut_ptr = value_as_future(live_fut3).expect("valid future");
        assert_eq!(unsafe { future_status(fut_ptr) }, FUTURE_CANCELLED);

        if !out.is_null() {
            unsafe { *out = Value::int(42) };
        }
        worker
    }

    let rt = Runtime::new(1, StackMaps::empty(), ptr::null());
    let sched = BexScheduler::with_worker_count(Arc::clone(&rt), 2);
    let mut main_worker = OSWorker::new(Arc::clone(&rt));
    let res = unsafe { sched.run_rust_root_task(&mut main_worker, root_driver, ptr::null(), 0) };
    assert_eq!(res.as_int(), Some(42));
    assert!(TOKIO_STARTED.load(Ordering::SeqCst));
    assert!(TOKIO_ABORTED.load(Ordering::SeqCst));
}

/// `NB-75`: Panicking `tokio_spawn` awaited inside a BEP-092 `//rust:async` function via
/// `baml_rt_async_await` is caught by `baml_native_rt` and delivered as a catchable BAML
/// `UserPanic` exception without aborting or killing the `OSWorker`.
#[test]
fn nb75_panicking_tokio_task_becomes_baml_user_panic() {
    unsafe extern "C" fn root_panic_driver(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let op = unsafe {
            __glue::spawn_owned_async(worker.cast::<BamlCtx>(), async {
                let v: i64 = tokio_spawn(async {
                    panic!("nb75 tokio task panic boom");
                })
                .await;
                v
            })
        };
        let (w1, _val) = unsafe { call_async_await_on_worker(worker, op, false) };
        worker = w1;
        assert!(
            unsafe { (*worker).has_exception() },
            "panicking TokioTask must set a BAML panic exception"
        );
        let (exc, _ctx) = unsafe { (*worker).take_exception() }.expect("panic exception");
        assert!(exc.is_panic(), "TokioTask panic must be marked as panic");

        // Follow-up healthy tokio_spawn on the exact same OSWorker succeeds!
        let op2 = unsafe {
            __glue::spawn_owned_async(worker.cast::<BamlCtx>(), async {
                tokio_spawn(async { 77_i64 }).await
            })
        };
        let (w2, val2) = unsafe { call_async_await_on_worker(worker, op2, false) };
        worker = w2;
        assert!(!unsafe { (*worker).has_exception() });
        assert_eq!(val2.as_int(), Some(77));
        if !out.is_null() {
            unsafe { *out = val2 };
        }
        worker
    }

    let rt = Runtime::new(0, StackMaps::empty(), ptr::null());
    let sched = BexScheduler::with_worker_count(Arc::clone(&rt), 1);
    let mut main_worker = OSWorker::new(Arc::clone(&rt));
    let res =
        unsafe { sched.run_rust_root_task(&mut main_worker, root_panic_driver, ptr::null(), 0) };
    assert!(!main_worker.has_exception());
    assert_eq!(res.as_int(), Some(77));
}

/// A Rust future that is always ready to be polled again must let other tasks
/// run on its worker.
#[test]
fn self_waking_future_lets_other_tasks_run() {
    static OTHER_RAN: AtomicBool = AtomicBool::new(false);

    unsafe extern "C" fn other_task(
        worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        _out: *mut Value,
    ) -> *mut OSWorker {
        OTHER_RAN.store(true, Ordering::SeqCst);
        worker
    }

    unsafe extern "C" fn root_driver(
        worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let closure = unsafe { alloc_rust_task_closure(&mut *worker, other_task, &[]) };
        let (hdr, pay) = value_to_parts(closure);
        let mut fut = Value::NULL;
        unsafe { baml_rt_spawn_closure(worker, hdr, pay, &raw mut fut) };

        let deadline = Instant::now() + Duration::from_secs(5);
        let busy = std::future::poll_fn(move |cx| {
            if OTHER_RAN.load(Ordering::SeqCst) || Instant::now() > deadline {
                return std::task::Poll::Ready(i64::from(OTHER_RAN.load(Ordering::SeqCst)));
            }
            cx.waker().wake_by_ref();
            std::task::Poll::Pending
        });
        let op = unsafe { __glue::spawn_owned_async(worker.cast::<BamlCtx>(), busy) };
        let (worker, val) = unsafe { call_async_await_on_worker(worker, op, false) };
        unsafe { *out = val };
        worker
    }

    let rt = Runtime::new(1, StackMaps::empty(), ptr::null());
    let sched = BexScheduler::with_worker_count(Arc::clone(&rt), 1);
    let mut main_worker = OSWorker::new(Arc::clone(&rt));
    let res = unsafe { sched.run_rust_root_task(&mut main_worker, root_driver, ptr::null(), 0) };
    assert_eq!(res.as_int(), Some(1), "the other task never ran");
}
