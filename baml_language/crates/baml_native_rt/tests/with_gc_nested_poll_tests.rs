//! Polling a BAML call inside `AsyncCx::with_gc` must be refused. It used to
//! leave the worker `IN_NATIVE`, so the collector could move a string that the
//! closure had borrowed, and its memory could be reused.

#![cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#![allow(unsafe_code)]

extern crate bex2_runtime;

use std::{
    convert::Infallible,
    ffi::c_void,
    future::Future,
    panic::{AssertUnwindSafe, catch_unwind},
    pin::Pin,
    ptr,
    sync::{Arc, Mutex},
    task::{Context, Waker},
};

use baml_native_rt::{__glue, Any, AsyncCx, AsyncRoot, BamlCtx, Func, Str};
use bex2_abi::{OSWorker, Runtime, value_from_parts};
use bex2_heap::StackMaps;
use bex2_heap_types::Value;
use bex2_scheduler::{BexScheduler, alloc_rust_task_closure, baml_rt_async_await};

const TEXT: &str = "my own text";

/// What the async function saw.
struct Seen {
    /// The panic message of the poll inside `with_gc`.
    refusal: Option<String>,
    /// The borrowed string after that poll.
    text: String,
    /// The string in a later `with_gc`.
    text_later: String,
    /// Whether the call still worked when awaited outside `with_gc`.
    call_succeeded: bool,
}

static SEEN: Mutex<Option<Seen>> = Mutex::new(None);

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

async fn poll_inside_with_gc<'s>(cx: &mut AsyncCx<'s>, function: &AsyncRoot<'s, Func<(), Any>>) {
    let text: AsyncRoot<'s, Str> = cx.with_gc(|gc| gc.alloc_async(TEXT.to_string()));
    let mut call = cx.call(function, &[]);

    let (refusal, text_after) = cx.with_gc(|gc| {
        let held = gc.str(&text);
        let polled = catch_unwind(AssertUnwindSafe(|| {
            let _ = Pin::new(&mut call).poll(&mut Context::from_waker(Waker::noop()));
        }));
        let refusal = polled
            .err()
            .and_then(|panic| panic.downcast_ref::<&str>().map(ToString::to_string));
        (refusal, held.to_string())
    });
    drop(call);

    // Being refused must not stop later, correct use.
    let text_later = cx.with_gc(|gc| gc.str(&text).to_string());
    let call_succeeded = cx.call(function, &[]).await.is_ok();

    *SEEN.lock().unwrap() = Some(Seen {
        refusal,
        text: text_after,
        text_later,
        call_succeeded,
    });
}

unsafe extern "C" fn callee(
    worker: *mut OSWorker,
    _args: *const Value,
    _argc: usize,
    out: *mut Value,
) -> *mut OSWorker {
    if !out.is_null() {
        unsafe { *out = Value::int(1) };
    }
    worker
}

unsafe extern "C" fn root_driver(
    worker: *mut OSWorker,
    _args: *const Value,
    _argc: usize,
    out: *mut Value,
) -> *mut OSWorker {
    let closure = unsafe { alloc_rust_task_closure(&mut *worker, callee, &[]) };
    let op = unsafe {
        __glue::spawn_gc_async(worker.cast::<BamlCtx>(), |mut cx| {
            let function: AsyncRoot<'static, Func<(), Any>> = __glue::root_async(&cx, closure);
            async move {
                poll_inside_with_gc(&mut cx, &function).await;
                Ok::<_, Infallible>(cx.with_gc(|gc| gc.alloc_async("done".to_string())))
            }
        })
    };
    let (worker, _) = unsafe { call_async_await_on_worker(worker, op, false) };
    if !out.is_null() {
        unsafe { *out = Value::int(1) };
    }
    worker
}

#[test]
fn polling_a_call_inside_with_gc_is_refused() {
    let runtime = Runtime::new(1, StackMaps::empty(), ptr::null());
    let scheduler = BexScheduler::with_worker_count(Arc::clone(&runtime), 1);
    let mut worker = OSWorker::new(Arc::clone(&runtime));
    unsafe { scheduler.run_rust_root_task(&mut worker, root_driver, ptr::null(), 0) };

    let seen = SEEN.lock().unwrap().take().expect("the function finished");
    let refusal = seen.refusal.expect("the poll inside `with_gc` panicked");
    assert!(refusal.contains("cannot run inside"), "{refusal}");
    assert_eq!(seen.text, TEXT);
    assert_eq!(seen.text_later, TEXT);
    assert!(seen.call_succeeded);
}
