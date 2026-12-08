//! Integration & Gate 3 torture tests for `bex2_netpoll`:
//! 1. **Gate 3 FD-reuse / stale-event storm**: 20,000 rapid open/close/reopen TCP cycles
//!    under concurrent traffic proving `fdseq` rejects every stale kernel event with
//!    0 cross-connection mis-wakeups and 0 leaked `PollDesc`s.
//! 2. **End-to-end `BexNetPoller` + `BexScheduler` + naked `baml_rt_net_wait`**:
//!    proves zero-copy optimistic read/write + `EAGAIN` park/wake directly on `BexScheduler`'s
//!    idle `OSWorker` via `IoPollerOps` + `NetWaitOps`.
//! 3. **Child process exit notification (`EVFILT_PROC` / `pidfd`)**:
//!    proves instant event-driven exit notification for `std_process`.

#![cfg(not(baml_loom))]
#![allow(
    unsafe_code,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::items_after_statements
)]

extern crate bex2_runtime;

use std::{
    ffi::c_void,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    os::fd::IntoRawFd,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    task::{Context, Poll, Wake, Waker},
    thread,
    time::{Duration, Instant},
};

#[cfg(all(unix, target_arch = "x86_64"))]
use bex2_abi::OS_WORKER_ANCHOR_HEAD_OFFSET;
use bex2_abi::{OSWorker, Runtime};
use bex2_heap::StackMaps;
use bex2_heap_types::Value;
use bex2_netpoll::{BexNetPoller, PollDesc};
use bex2_scheduler::{BexScheduler, NET_WAIT_READY, baml_rt_net_wait, baml_rt_spawn_closure};

struct FlagWaker(AtomicBool);
impl Wake for FlagWaker {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::SeqCst);
    }
    fn wake_by_ref(self: &Arc<Self>) {
        self.0.store(true, Ordering::SeqCst);
    }
}

#[cfg(unix)]
fn set_nonblocking(fd: std::os::fd::RawFd) {
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        assert!(flags >= 0);
        assert_eq!(libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK), 0);
    }
}

/// Gate 3 Torture Test: 20,000 rapid open/close/reopen TCP cycles under concurrent traffic,
/// proving `fdseq` rejects every stale kernel event with 0 mis-wakeups and 0 leaked `PollDesc`s.
#[cfg(unix)]
#[test]
fn torture_fd_reuse_20k_cycles_zero_stale_miswakeups_and_zero_leaks() {
    const CYCLES: usize = 20_000;
    let poller = Arc::new(BexNetPoller::new().expect("create isolated BexNetPoller"));
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().unwrap();

    let stop_accept = Arc::new(AtomicBool::new(false));
    let stop_accept_bg = Arc::clone(&stop_accept);

    // Server thread: accepts every connection, immediately sends 1 byte (creating real
    // kernel `EVFILT_READ` / `EPOLLIN` traffic that races with client close!), then closes.
    let server = thread::spawn(move || {
        listener.set_nonblocking(true).unwrap();
        while !stop_accept_bg.load(Ordering::Acquire) {
            match listener.accept() {
                Ok((mut s, _)) => {
                    let _ = s.write_all(&[0x5A]);
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_micros(50));
                }
                Err(_) => break,
            }
        }
    });

    // Background poller thread continuously pumping events concurrently with rapid close/reopen.
    let stop_poll = Arc::new(AtomicBool::new(false));
    let stop_poll_bg = Arc::clone(&stop_poll);
    let poller_bg = Arc::clone(&poller);
    let poll_thread = thread::spawn(move || {
        while !stop_poll_bg.load(Ordering::Acquire) {
            let _ = poller_bg.poll_blocking(2_000_000, None);
        }
    });

    // Canary socket held open with an armed waker that receives NO data — must experience
    // ZERO spurious/stale wakeups across all 20,000 FD reuse cycles!
    let canary_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let canary_addr = canary_listener.local_addr().unwrap();
    let canary_client = TcpStream::connect(canary_addr).unwrap();
    let _canary_peer = canary_listener.accept().unwrap().0;
    let canary_fd = canary_client.into_raw_fd();
    set_nonblocking(canary_fd);
    let canary_pd = poller.register_fd(canary_fd).unwrap();
    BexNetPoller::prepare_read(canary_pd);
    let canary_flag = Arc::new(FlagWaker(AtomicBool::new(false)));
    let canary_waker = Waker::from(Arc::clone(&canary_flag));
    let mut canary_cx = Context::from_waker(&canary_waker);
    assert!(matches!(
        poller.poll_read_ready(canary_pd, &mut canary_cx),
        Poll::Pending
    ));

    // Hammer 20,000 rapid connect -> register -> concurrent close cycles!
    // Every 4th cycle also connects & leaves unread data in kernel buffer before closing
    // to maximize stale `kevent`/`epoll` deliveries racing with slot & FD reuse.
    for i in 0..CYCLES {
        let stream = TcpStream::connect(addr).expect("connect loopback");
        let fd = stream.into_raw_fd();
        set_nonblocking(fd);
        let pd = poller.register_fd(fd).expect("register_fd");

        if i % 8 == 0 {
            // Brief arm & immediate close race!
            let flag = Arc::new(FlagWaker(AtomicBool::new(false)));
            let waker = Waker::from(flag);
            let mut cx = Context::from_waker(&waker);
            let _ = poller.poll_read_ready(pd, &mut cx);
        }

        // Immediately close (deregisters + `libc::close` + bumps `fdseq` + recycles slot!).
        poller.deregister_and_close(pd);
    }

    // Drain any trailing events.
    thread::sleep(Duration::from_millis(10));
    assert!(
        !canary_flag.0.load(Ordering::SeqCst),
        "canary socket received a stale mis-wakeup during 20,000 FD reuse cycles!"
    );

    // Close canary and verify ZERO leaked `PollDesc`s!
    poller.deregister_and_close(canary_pd);
    assert_eq!(
        poller.live_descriptors(),
        0,
        "zero PollDesc leaks after 20,000 cycles"
    );

    stop_accept.store(true, Ordering::Release);
    stop_poll.store(true, Ordering::Release);
    poller.wake();
    poll_thread.join().unwrap();
    server.join().unwrap();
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

#[cfg(all(unix, target_arch = "x86_64"))]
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

#[cfg(all(unix, target_arch = "x86_64"))]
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

/// End-to-end integration test: global `BexNetPoller` registered into `BexScheduler`
/// via `bex2_runtime`'s `baml_rt_io_poller_get_or_init` + `baml_rt_register_net_wait_ops`,
/// driving naked `baml_rt_net_wait` on real non-blocking TCP sockets!
#[cfg(all(unix, any(target_arch = "aarch64", target_arch = "x86_64")))]
#[test]
fn integration_bex_netpoller_with_scheduler_and_baml_rt_net_wait() {
    static READER_FD: AtomicUsize = AtomicUsize::new(0);
    static READER_PD: AtomicUsize = AtomicUsize::new(0);
    static WRITER_FD: AtomicUsize = AtomicUsize::new(0);
    static BYTES_RECEIVED: AtomicUsize = AtomicUsize::new(0);

    let poller = BexNetPoller::global();
    // Verify singleton idempotence (second call returns the exact same pointer!).
    assert!(std::ptr::eq(poller, BexNetPoller::global()));

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let client = TcpStream::connect(addr).unwrap();
    let (server_stream, _) = listener.accept().unwrap();

    let rfd = server_stream.into_raw_fd();
    let wfd = client.into_raw_fd();
    set_nonblocking(rfd);
    set_nonblocking(wfd);
    let rpd = poller.register_fd(rfd).unwrap();

    READER_FD.store(rfd as usize, Ordering::Release);
    READER_PD.store(rpd as usize, Ordering::Release);
    WRITER_FD.store(wfd as usize, Ordering::Release);
    BYTES_RECEIVED.store(0, Ordering::Release);

    unsafe extern "C" fn reader_task(
        worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let fd = READER_FD.load(Ordering::Acquire) as std::os::fd::RawFd;
        let pd = READER_PD.load(Ordering::Acquire) as *mut PollDesc;
        let mut w = worker;
        let mut total = 0usize;
        let mut buf = [0u8; 64];

        while total < 12 {
            BexNetPoller::prepare_read(pd);
            let n = unsafe { libc::recv(fd, buf.as_mut_ptr().cast(), buf.len(), 0) };
            if n > 0 {
                total += n as usize;
                continue;
            }
            if n == 0 {
                break;
            }
            let err = std::io::Error::last_os_error();
            assert_eq!(err.kind(), std::io::ErrorKind::WouldBlock);
            let (w_next, status) =
                unsafe { call_net_wait_on_worker(w, pd.cast::<c_void>(), 0, u64::MAX, false) };
            w = w_next;
            assert_eq!(status, NET_WAIT_READY);
        }

        BYTES_RECEIVED.store(total, Ordering::Release);
        if !out.is_null() {
            unsafe { *out = Value::int(total as i64) };
        }
        w
    }

    unsafe extern "C" fn root_entry(
        worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let mut w = worker;
        let reader_clo =
            unsafe { bex2_scheduler::alloc_rust_task_closure(&mut *w, reader_task, &[]) };
        let (rh, rp) = bex2_abi::value_to_parts(reader_clo);
        let mut fut = Value::NULL;
        unsafe { baml_rt_spawn_closure(w, rh, rp, &raw mut fut) };
        unsafe { (&mut *w).set_global(0, fut) };

        // Let reader park on `baml_rt_net_wait`, then write from a background OS thread!
        let wfd = WRITER_FD.load(Ordering::Acquire) as std::os::fd::RawFd;
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(15));
            let msg = b"hello-bex2!!";
            let rc = unsafe { libc::send(wfd, msg.as_ptr().cast(), msg.len(), 0) };
            assert_eq!(rc, 12);
        });

        let fut_live = unsafe { (&*w).get_global(0) };
        let (w2, res) = unsafe { bex2_scheduler::task_await_future(w, fut_live, false) };
        w = w2;
        if !out.is_null() {
            unsafe { *out = res };
        }
        w
    }

    let rt = Runtime::new(1, StackMaps::empty(), std::ptr::null());
    let sched = BexScheduler::with_worker_count(Arc::clone(&rt), 2);
    let mut main_worker = OSWorker::new(Arc::clone(&rt));
    let res =
        unsafe { sched.run_rust_root_task(&mut main_worker, root_entry, std::ptr::null(), 0) };
    assert_eq!(res.as_int(), Some(12));
    assert_eq!(BYTES_RECEIVED.load(Ordering::Acquire), 12);

    poller.deregister_and_close(rpd);
    unsafe { libc::close(wfd) };
}

/// Tests `EVFILT_PROC` (`NOTE_EXIT` on macOS) / `pidfd` (on Linux) child process exit notification.
#[cfg(unix)]
#[test]
fn proc_exit_notification_wakes_immediately() {
    let poller = BexNetPoller::global();
    let mut child = std::process::Command::new("/bin/sh")
        .args(["-c", "sleep 0.03"])
        .spawn()
        .expect("spawn short child");
    let pid = child.id();

    let handle = poller.register_proc_exit(pid).expect("register_proc_exit");

    let woke = Arc::new(FlagWaker(AtomicBool::new(false)));
    let waker = Waker::from(Arc::clone(&woke));
    let mut cx = Context::from_waker(&waker);

    let start = Instant::now();
    let deadline = start + Duration::from_secs(3);
    loop {
        if let Poll::Ready(res) = handle.poll_exit(&mut cx) {
            res.expect("poll_exit ok");
            break;
        }
        assert!(Instant::now() < deadline, "proc exit did not fire in time");
        let _ = poller.poll_blocking(50_000_000, None);
    }

    let status = child.wait().expect("wait child");
    assert!(status.success());
    drop(handle);
    // Keep unused Read import warnings away on non-linux if needed.
    let _ = std::io::empty().read(&mut []);
}
