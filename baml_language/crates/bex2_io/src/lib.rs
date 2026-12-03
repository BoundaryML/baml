//! Optional Tokio-backed direct-poll I/O plugin archive (`libbex2_io.a`) for `bex2`.
//!
//! Pure-compute, `spawn`/`await`, and `sleep`-only BAML programs NEVER link this
//! archive (zero Tokio/reqwest/rustls symbols or binary bloat). Programs that
//! reference `$rust_io_function` builtins (`baml.fs.*`, `baml.http.*`,
//! `baml.net.*`, `baml.sys.{shell,run,...}`) conditionally link `libbex2_io.a`
//! and drive every operation via the compiled async-driver loop:
//!
//! ```text
//! op = baml_io_<op>_start(worker, ...)
//! loop:
//!   status = baml_rt_async_poll(worker, op, &out)
//!   if status == 0 (DONE)  -> use out
//!   if status == 2 (THREW) -> unwind
//!   baml_rt_io_wait(op, shielded)
//!   if worker.has_exception -> baml_rt_async_drop(op); unwind
//! ```
//!
//! Zero Rust frames ever live on a suspended `BexTask` stack.

#![allow(
    unsafe_code,
    clippy::cast_ptr_alignment,
    clippy::missing_safety_doc,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss
)]

pub mod fs;
pub mod http;
pub mod net;
pub mod operation;
pub mod reactor;
pub mod sys;
pub mod value_conv;
pub mod waker;

pub use fs::{
    FileHandle, baml_io_fs_canonicalize_start, baml_io_fs_exists_start,
    baml_io_fs_file_bytes_start, baml_io_fs_file_close_start, baml_io_fs_file_flush_start,
    baml_io_fs_file_read_start, baml_io_fs_file_seek_from_start, baml_io_fs_file_write_some_start,
    baml_io_fs_mkdir_start, baml_io_fs_open_start, baml_io_fs_read_start,
    baml_io_fs_remove_dir_all_start, baml_io_fs_remove_dir_start, baml_io_fs_remove_start,
    baml_io_fs_rename_start, baml_io_fs_size_start, baml_io_fs_write_bytes_start,
    baml_io_fs_write_start,
};
pub use http::{
    HttpResponseBody, ResponseBodyState, baml_io_http_fetch_start,
    baml_io_http_response_bytes_start, baml_io_http_response_new_start,
    baml_io_http_response_text_start, baml_io_http_send_start,
};
pub use net::{
    TcpListenerHandle, TcpStreamHandle, baml_io_net_tcp_close_start, baml_io_net_tcp_connect_start,
    baml_io_net_tcp_listener_accept_start, baml_io_net_tcp_listener_bind_start,
    baml_io_net_tcp_listener_close_start, baml_io_net_tcp_read_start,
    baml_io_net_tcp_write_some_start,
};
pub use operation::{
    ASYNC_POLL_DONE, ASYNC_POLL_THREW, ASYNC_POLL_WAIT, AsyncOperation, ErrorClasses, IoError,
    IoOutcome, IoPayload, baml_rt_async_drop, baml_rt_async_poll, start_operation,
};
pub use reactor::{http_client, is_reactor_started, reactor_handle};
pub use sys::{
    baml_io_sys_current_dir_start, baml_io_sys_pid_start, baml_io_sys_platform_start,
    baml_io_sys_run_start, baml_io_sys_shell_start,
};
pub use waker::{BexTaskWaker, WakeHandle};

#[cfg(test)]
mod tests {
    use std::{
        ptr,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        time::Duration,
    };

    use bex2_heap::{EXTERNAL_STRING_THRESHOLD, OSWorker, Runtime, StackMaps};
    use bex2_heap_types::{
        object::{BytesObject, ExternalStringObject, OSWorkerHeader},
        value::{Value, tag},
    };
    use bex2_scheduler::{Scheduler, TASK_PARKED, TASK_RUNNABLE};

    use super::*;

    fn new_test_worker() -> (Arc<Runtime>, Arc<Scheduler>, Box<OSWorker>) {
        let runtime = Runtime::new(0, StackMaps::empty(), ptr::null());
        let scheduler = Scheduler::with_worker_count(Arc::clone(&runtime), 1);
        let worker = OSWorker::new(Arc::clone(&runtime));
        (runtime, scheduler, worker)
    }

    #[test]
    fn direct_poll_ready_fast_path_completes_with_zero_parks() {
        let (_runtime, _sched, mut worker) = new_test_worker();
        let hdr = (&raw mut worker.header).cast::<OSWorkerHeader>();

        let op = unsafe { baml_io_sys_pid_start(hdr) };
        assert!(!op.is_null());

        let mut out = Value::NULL;
        let status = unsafe { baml_rt_async_poll(hdr, op, &raw mut out) };
        assert_eq!(status, ASYNC_POLL_DONE);
        assert_eq!(out.as_int(), Some(i64::from(std::process::id())));
        assert!(!worker.has_exception());
    }

    #[test]
    fn pending_operation_wakes_parked_bex_task_via_waker() {
        let (_runtime, sched, mut worker) = new_test_worker();
        let task = sched.tasks.allocate();
        let task_gen = unsafe { (*task).generation(Ordering::Acquire) };
        worker.header.current_task = task.cast::<std::ffi::c_void>();

        let (tx, rx) = tokio::sync::oneshot::channel::<String>();
        let op = start_operation(&worker, ErrorClasses::default(), async move {
            let msg = rx
                .await
                .map_err(|e| IoError::Io(format!("channel closed: {e}")))?;
            Ok(IoPayload::String(msg))
        });

        let hdr = (&raw mut worker.header).cast::<OSWorkerHeader>();
        let mut out = Value::NULL;

        // First poll returns Pending -> ASYNC_POLL_WAIT.
        let st1 = unsafe { baml_rt_async_poll(hdr, op, &raw mut out) };
        assert_eq!(st1, ASYNC_POLL_WAIT);
        assert!(!unsafe { (*task).io_notified.load(Ordering::Acquire) });

        // Simulate scheduler parking the task.
        unsafe { (*task).set_state(TASK_PARKED, Ordering::Release) };

        // Complete the oneshot from another thread; Tokio invokes `BexTaskWaker::wake`.
        tx.send("woken-from-tokio".to_string()).unwrap();

        // Task must be marked `io_notified == true` and transitioned to `TASK_RUNNABLE`.
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !unsafe { (*task).io_notified.load(Ordering::Acquire) } {
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for BexTaskWaker to wake BexTask"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(unsafe { (*task).state(Ordering::Acquire) }, TASK_RUNNABLE);
        assert_eq!(unsafe { (*task).generation(Ordering::Acquire) }, task_gen);

        // Second poll completes immediately and returns the string Value.
        let st2 = unsafe { baml_rt_async_poll(hdr, op, &raw mut out) };
        assert_eq!(st2, ASYNC_POLL_DONE);
        assert_eq!(
            value_conv::extract_string(out).as_deref(),
            Some("woken-from-tokio")
        );

        worker.header.current_task = ptr::null_mut();
        unsafe { sched.tasks.free(task) };
    }

    #[test]
    fn async_drop_releases_in_flight_future_on_cancellation() {
        struct DropTracker(Arc<AtomicBool>);
        impl Drop for DropTracker {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }

        let (_runtime, _sched, mut worker) = new_test_worker();
        let dropped = Arc::new(AtomicBool::new(false));
        let tracker = DropTracker(Arc::clone(&dropped));

        let op = start_operation(&worker, ErrorClasses::default(), async move {
            let _guard = tracker;
            std::future::pending::<IoOutcome>().await
        });

        let hdr = (&raw mut worker.header).cast::<OSWorkerHeader>();
        let mut out = Value::NULL;
        let status = unsafe { baml_rt_async_poll(hdr, op, &raw mut out) };
        assert_eq!(status, ASYNC_POLL_WAIT);
        assert!(!dropped.load(Ordering::SeqCst));

        // Simulate cancellation unwinding via `baml_rt_async_drop`.
        unsafe { baml_rt_async_drop(op) };
        assert!(
            dropped.load(Ordering::SeqCst),
            "in-flight future must be dropped on cancellation"
        );
    }

    #[test]
    fn zero_copy_external_string_and_bytes_survive_gc_stress() {
        let (_runtime, _sched, mut worker) = new_test_worker();
        let hdr = (&raw mut worker.header).cast::<OSWorkerHeader>();

        // 16 KiB UTF-8 payload (>= EXTERNAL_STRING_THRESHOLD = 4 KiB).
        let big_text: String = "abcdefgh".repeat(2048);
        assert!(big_text.len() >= EXTERNAL_STRING_THRESHOLD);
        let expected_bytes = big_text.as_bytes().to_vec();

        let text_arc: Arc<[u8]> = Arc::from(big_text.into_bytes().into_boxed_slice());
        let orig_str_ptr = text_arc.as_ptr();
        let bytes_arc: Arc<[u8]> = Arc::from(expected_bytes.clone().into_boxed_slice());
        let orig_bytes_ptr = bytes_arc.as_ptr();

        let op_str = start_operation(&worker, ErrorClasses::default(), async move {
            Ok(IoPayload::ExternalUtf8(text_arc))
        });
        let op_bytes = start_operation(&worker, ErrorClasses::default(), async move {
            Ok(IoPayload::Bytes(bytes_arc))
        });

        let mark = worker.root_mark();
        let mut str_val = Value::NULL;
        let mut bytes_val = Value::NULL;
        assert_eq!(
            unsafe { baml_rt_async_poll(hdr, op_str, &raw mut str_val) },
            ASYNC_POLL_DONE
        );
        let r_str = worker.push_root(str_val);
        assert_eq!(
            unsafe { baml_rt_async_poll(hdr, op_bytes, &raw mut bytes_val) },
            ASYNC_POLL_DONE
        );
        let r_bytes = worker.push_root(bytes_val);
        let str_val = worker.get_root(r_str);
        let bytes_val = worker.get_root(r_bytes);

        assert_eq!(str_val.type_id(), tag::EXTERNAL_STRING);
        assert_eq!(bytes_val.type_id(), tag::BYTES);

        // Verify true zero-copy: off-heap `data_ptr` matches original `Arc<[u8]>` pointer!
        let ext_obj = str_val.as_ptr_unchecked().cast::<ExternalStringObject>();
        let bytes_obj = bytes_val.as_ptr_unchecked().cast::<BytesObject>();
        assert_eq!(unsafe { (*ext_obj).data_ptr }, orig_str_ptr);
        assert_eq!(
            unsafe { (*bytes_obj).data_ptr.cast_const() },
            orig_bytes_ptr
        );

        // Force multiple Stop-The-World Cheney GC cycles;
        // off-heap pointers must stay untouched while shells relocate cleanly.
        for _ in 0..5 {
            worker.collect(0);
        }
        let moved_str = worker.get_root(r_str);
        let moved_bytes = worker.get_root(r_bytes);
        worker.pop_roots_to(mark);

        let moved_ext_obj = moved_str.as_ptr_unchecked().cast::<ExternalStringObject>();
        let moved_bytes_obj = moved_bytes.as_ptr_unchecked().cast::<BytesObject>();
        assert_eq!(unsafe { (*moved_ext_obj).data_ptr }, orig_str_ptr);
        assert_eq!(
            unsafe { (*moved_bytes_obj).data_ptr.cast_const() },
            orig_bytes_ptr
        );
        assert_eq!(
            value_conv::extract_bytes_arc(moved_bytes).as_deref(),
            Some(expected_bytes.as_slice())
        );
        assert_eq!(
            value_conv::extract_string(moved_str).as_deref(),
            Some(std::str::from_utf8(&expected_bytes).unwrap())
        );
    }

    #[test]
    fn fs_read_write_roundtrip_via_direct_poll() {
        let (_runtime, sched, mut worker) = new_test_worker();
        let task = sched.tasks.allocate();
        worker.header.current_task = task.cast::<std::ffi::c_void>();
        let hdr = (&raw mut worker.header).cast::<OSWorkerHeader>();

        let dir = std::env::temp_dir().join(format!("bex2_io_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let file_path = dir.join("roundtrip.txt");
        let path_str = file_path.to_str().unwrap();

        let payload = "hello-bex2-io-".repeat(512); // > 4 KiB -> ExternalStringObject
        let mark = worker.root_mark();
        let path_val = worker.alloc_string(path_str);
        let r_path = worker.push_root(path_val);
        let content_val = worker.alloc_string(&payload);
        let path_val = worker.get_root(r_path);
        worker.pop_roots_to(mark);

        let drive = |w: &mut OSWorker, op: *mut std::ffi::c_void| -> Value {
            let wh = (&raw mut w.header).cast::<OSWorkerHeader>();
            let mut out = Value::NULL;
            loop {
                match unsafe { baml_rt_async_poll(wh, op, &raw mut out) } {
                    ASYNC_POLL_DONE => return out,
                    ASYNC_POLL_WAIT => {
                        while !unsafe { (*task).io_notified.load(Ordering::Acquire) } {
                            std::thread::sleep(Duration::from_millis(1));
                        }
                    }
                    ASYNC_POLL_THREW => panic!("unexpected IO error"),
                    other => panic!("unexpected poll status {other}"),
                }
            }
        };

        let write_op = unsafe {
            baml_io_fs_write_start(
                hdr,
                ptr::null(),
                path_val.header.0,
                path_val.payload.0,
                content_val.header.0,
                content_val.payload.0,
            )
        };
        let written = drive(&mut worker, write_op);
        assert_eq!(written.as_int(), Some(payload.len() as i64));

        let path_val2 = worker.alloc_string(path_str);
        let read_op = unsafe {
            baml_io_fs_read_start(
                hdr,
                ptr::null(),
                ptr::null(),
                path_val2.header.0,
                path_val2.payload.0,
            )
        };
        let read_val = drive(&mut worker, read_op);
        assert_eq!(read_val.type_id(), tag::EXTERNAL_STRING);
        assert_eq!(
            value_conv::extract_string(read_val).as_deref(),
            Some(payload.as_str())
        );

        let _ = std::fs::remove_dir_all(&dir);
        worker.header.current_task = ptr::null_mut();
        unsafe { sched.tasks.free(task) };
    }

    #[test]
    fn wake_handle_firing_after_scheduler_and_runtime_drop_is_safe_no_uaf() {
        let (handle, waker) = {
            let (runtime, sched, mut worker) = new_test_worker();
            let task = sched.tasks.allocate();
            let task_gen = unsafe { (*task).generation(Ordering::Acquire) };
            worker.header.current_task = task.cast::<std::ffi::c_void>();

            let handle = WakeHandle::new(Some(sched.wake_gate()), task, task_gen);
            let waker = BexTaskWaker::from_handle(&handle);

            worker.header.current_task = ptr::null_mut();
            unsafe { sched.tasks.free(task) };
            drop(worker);
            drop(sched);
            drop(runtime);
            (handle, waker)
        };

        // Firing from another thread AFTER Scheduler + BexTaskSlab + Runtime have all
        // been dropped must cleanly observe `None` in `SchedulerWakeGate` (zero UAF!).
        let t = std::thread::spawn(move || {
            waker.wake_by_ref();
            handle.wake_task();
            waker.wake();
        });
        t.join().unwrap();
    }
}
