//! Rust code on the stack of a task can use large frames and catch panics. On Windows both
//! need the thread's record of its stack bounds to follow each switch.
#![cfg(all(not(stackless), any(target_arch = "aarch64", target_arch = "x86_64")))]
#![allow(unsafe_code)]

use std::{ffi::c_void, hint::black_box, panic, ptr, sync::Arc};

use bex2_abi::{OSWorker, Runtime};
use bex2_heap::StackMaps;
use bex2_heap_types::Value;
use bex2_scheduler::{BexScheduler, call_on_thread_stack};
use bex2_scheduler_test_support::{RustRootTask, task_sleep_ns};

/// Catches a panic below a frame of `N` bytes, and returns whether that went well.
#[inline(never)]
fn catches_a_panic<const N: usize>() -> bool {
    let mut frame = [1_u8; N];
    let caught = panic::catch_unwind(|| {
        let mut inner = [2_u8; N];
        black_box(&mut inner);
        panic::resume_unwind(Box::new(inner[N / 2]));
    });
    black_box(&mut frame);
    frame.iter().all(|&byte| byte == 1)
        && caught.is_err_and(|payload| payload.downcast_ref::<u8>() == Some(&2))
}

unsafe extern "C" fn on_thread_stack(ok: *mut c_void) {
    // More than the thread has used so far, so that its stack has to grow.
    unsafe { *ok.cast::<bool>() &= catches_a_panic::<{ 128 * 1024 }>() };
}

unsafe extern "C" fn root(
    mut worker: *mut OSWorker,
    _args: *const Value,
    _argc: usize,
    out: *mut Value,
) -> *mut OSWorker {
    let mut ok = true;
    for _ in 0..20 {
        ok &= catches_a_panic::<{ 16 * 1024 }>();
        unsafe { call_on_thread_stack(worker, on_thread_stack, (&raw mut ok).cast()) };
        ok &= catches_a_panic::<{ 16 * 1024 }>();
        // It may continue on another thread.
        worker = unsafe { task_sleep_ns(worker, 100_000, false) };
    }
    unsafe { *out = Value::int(i64::from(ok)) };
    worker
}

#[test]
fn panics_are_caught_on_the_stack_of_a_task() {
    for workers in [1, 4] {
        let rt = Runtime::new(0, StackMaps::empty(), ptr::null());
        let mut worker = OSWorker::new(Arc::clone(&rt));
        let sched = BexScheduler::with_worker_count(rt, workers);
        let ok = unsafe { sched.run_rust_root_task(&mut worker, root, ptr::null(), 0) };
        sched.detach();
        assert_eq!(ok.as_int(), Some(1));
        // The thread's own stack still works.
        assert!(catches_a_panic::<{ 256 * 1024 }>());
    }
}
