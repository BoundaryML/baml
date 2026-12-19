#![allow(
    unsafe_code,
    clippy::missing_safety_doc,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::not_unsafe_ptr_arg_deref
)]

pub mod poll_desc;
pub(crate) mod sync_primitives;
#[cfg(not(baml_loom))]
mod sys;

use std::ffi::c_void;
#[cfg(not(baml_loom))]
use std::{
    io,
    task::{Context, Poll},
};

pub use poll_desc::{
    ArmOutcome, BexTaskGate, CloseOutcome, LIFECYCLE_CLOSED, LIFECYCLE_REF_MASK,
    LIFECYCLE_SEQ_MASK, LIFECYCLE_SEQ_SHIFT, MAX_POLL_DESC_CHUNKS, POLL_DESC_FLAG_EVENT_ERR,
    POLL_DESC_FLAG_PROC, POLL_DESC_FLAG_PROC_EXITED, POLL_DESC_FLAG_READ_EOF,
    POLL_DESC_FLAG_WRITE_EOF, POLL_DESCS_PER_CHUNK, PollDescriptor, PollDescriptorSlab, PollMode,
    PollWaiter, WAKE_TOKEN, WakeGateDropFn, WakeGateWakeFn, pack_lifecycle, pack_poll_token,
    unpack_lifecycle, unpack_poll_token,
};
#[cfg(not(baml_loom))]
pub use sys::Interest;

#[cfg(not(baml_loom))]
use crate::{
    sync_primitives::{AtomicUsize, Ordering},
    sys::{ProcRegOutcome, SysEvent, SysPoller},
};

pub type IoWakeCallbackFn = unsafe extern "C" fn(
    sched_ctx: *mut c_void,
    item_raw: *mut u8,
    expected_gen: u32,
    owner_gate: *const c_void,
);

#[repr(C)]
#[derive(Clone, Copy)]
pub struct IoPollerOps {
    pub poll_nonblocking: unsafe extern "C" fn(
        state: *mut c_void,
        wake_cb: IoWakeCallbackFn,
        sched_ctx: *mut c_void,
    ) -> usize,
    pub poll_blocking: unsafe extern "C" fn(
        state: *mut c_void,
        timeout_ns: u64,
        wake_cb: IoWakeCallbackFn,
        sched_ctx: *mut c_void,
    ) -> usize,
    pub wake: unsafe extern "C" fn(state: *mut c_void),
    pub has_waiters: unsafe extern "C" fn(state: *mut c_void) -> u8,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct NetWaitOps {
    pub try_arm: unsafe extern "C" fn(
        poll_desc: *mut c_void,
        mode: u32,
        task: *mut c_void,
        task_gen: u32,
        wake_gate: *const c_void,
        gate_wake: WakeGateWakeFn,
        gate_drop: WakeGateDropFn,
    ) -> i64,
    pub cancel_wait:
        unsafe extern "C" fn(poll_desc: *mut c_void, mode: u32, task: *mut c_void, task_gen: u32),
}

#[cfg(not(baml_loom))]
unsafe extern "C" {
    fn baml_rt_io_poller_get_or_init(
        init_fn: unsafe extern "C" fn() -> *mut c_void,
        ops: *const IoPollerOps,
    ) -> *mut c_void;
    fn baml_rt_register_net_wait_ops(ops: *const NetWaitOps);
}

#[cfg(not(baml_loom))]
pub struct InFlightGuard<'a> {
    poller: &'a BexNetPoller,
    desc: *mut PollDescriptor,
    fd: i64,
}

#[cfg(not(baml_loom))]
impl InFlightGuard<'_> {
    #[inline]
    pub const fn raw_fd(&self) -> i64 {
        self.fd
    }

    #[inline]
    pub fn prepare(&self, mode: PollMode) -> u64 {
        unsafe { &*self.desc }.prepare(mode)
    }

    #[inline]
    pub fn prepare_read(&self) -> u64 {
        self.prepare(PollMode::Read)
    }

    #[inline]
    pub fn prepare_write(&self) -> u64 {
        self.prepare(PollMode::Write)
    }

    #[inline]
    pub fn readiness_gen(&self, mode: PollMode) -> u64 {
        unsafe { &*self.desc }.readiness_gen(mode)
    }

    #[inline]
    pub fn clear_ready_if_gen(&self, mode: PollMode, expected_gen: u64) {
        unsafe { &*self.desc }.clear_ready_if_gen(mode, expected_gen);
    }
}

#[cfg(not(baml_loom))]
impl Drop for InFlightGuard<'_> {
    #[inline]
    fn drop(&mut self) {
        self.poller.release_ref(self.desc);
    }
}

#[cfg(not(baml_loom))]
pub struct OwnedPollHandle {
    poller: &'static BexNetPoller,
    desc: *mut PollDescriptor,
    fd_generation: u64,
}

#[cfg(not(baml_loom))]
unsafe impl Send for OwnedPollHandle {}
#[cfg(not(baml_loom))]
unsafe impl Sync for OwnedPollHandle {}

#[cfg(not(baml_loom))]
impl OwnedPollHandle {
    #[cfg(unix)]
    pub fn register(fd: std::os::fd::RawFd, interest: Interest) -> io::Result<Self> {
        BexNetPoller::global().register_fd_handle(fd, interest)
    }

    #[inline]
    pub const fn poll_desc(&self) -> *mut PollDescriptor {
        self.desc
    }

    #[inline]
    pub const fn fd_generation(&self) -> u64 {
        self.fd_generation
    }

    #[inline]
    pub fn is_closed(&self) -> bool {
        if self.desc.is_null() {
            return true;
        }
        unsafe { &*self.desc }.is_closed_for(self.fd_generation)
    }

    #[inline]
    pub fn raw_fd(&self) -> i64 {
        if self.is_closed() {
            return -1;
        }
        unsafe { &*self.desc }.raw_fd()
    }

    #[inline]
    pub fn try_acquire(&self) -> io::Result<InFlightGuard<'_>> {
        if self.desc.is_null() {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "descriptor is closed",
            ));
        }
        let desc = unsafe { &*self.desc };
        if !desc.try_acquire_ref(self.fd_generation) {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "descriptor is closed",
            ));
        }
        let fd = desc.raw_fd();
        Ok(InFlightGuard {
            poller: self.poller,
            desc: self.desc,
            fd,
        })
    }

    #[inline]
    pub fn readiness_gen(&self, mode: PollMode) -> u64 {
        if self.desc.is_null() {
            return 0;
        }
        unsafe { &*self.desc }.readiness_gen(mode)
    }

    #[inline]
    pub fn poll_ready_since(
        &self,
        mode: PollMode,
        observed_gen: u64,
        prev_waiter_id: u64,
        cx: &mut Context<'_>,
    ) -> (Poll<io::Result<()>>, u64) {
        if self.desc.is_null() {
            return (
                Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "descriptor is closed",
                ))),
                0,
            );
        }
        unsafe { &*self.desc }.poll_waker_ready_with_dedup(
            mode,
            Some(self.fd_generation),
            Some(observed_gen),
            prev_waiter_id,
            false,
            cx.waker(),
            &self.poller.active_waiters,
        )
    }

    #[inline]
    pub fn poll_ready(
        &self,
        mode: PollMode,
        prev_waiter_id: u64,
        cx: &mut Context<'_>,
    ) -> (Poll<io::Result<()>>, u64) {
        if self.desc.is_null() {
            return (
                Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "descriptor is closed",
                ))),
                0,
            );
        }
        unsafe { &*self.desc }.poll_waker_ready_with_dedup(
            mode,
            Some(self.fd_generation),
            None,
            prev_waiter_id,
            false,
            cx.waker(),
            &self.poller.active_waiters,
        )
    }

    #[inline]
    pub fn poll_ready_dedup(&self, mode: PollMode, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if self.desc.is_null() {
            return Poll::Ready(Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "descriptor is closed",
            )));
        }
        unsafe { &*self.desc }
            .poll_waker_ready_with_dedup(
                mode,
                Some(self.fd_generation),
                None,
                0,
                true,
                cx.waker(),
                &self.poller.active_waiters,
            )
            .0
    }

    #[inline]
    pub fn clear_waker(&self, mode: PollMode, waiter_id: u64) -> bool {
        if self.desc.is_null() || waiter_id == 0 {
            return false;
        }
        unsafe { &*self.desc }.clear_waker(
            mode,
            Some(self.fd_generation),
            waiter_id,
            &self.poller.active_waiters,
        )
    }

    #[inline]
    pub fn close(&self) {
        if !self.desc.is_null() {
            self.poller
                .deregister_and_close_seq(self.desc, self.fd_generation);
        }
    }
}

#[cfg(not(baml_loom))]
impl Drop for OwnedPollHandle {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(not(baml_loom))]
const POLL_BATCH_SIZE: usize = 128;

#[cfg(not(baml_loom))]
pub struct BexNetPoller {
    sys: SysPoller,
    slab: PollDescriptorSlab,
    active_waiters: AtomicUsize,
}

#[cfg(not(baml_loom))]
unsafe impl Send for BexNetPoller {}
#[cfg(not(baml_loom))]
unsafe impl Sync for BexNetPoller {}

#[cfg(not(baml_loom))]
pub struct ProcExitHandle {
    handle: Option<OwnedPollHandle>,
    already_exited: bool,
}

#[cfg(not(baml_loom))]
impl ProcExitHandle {
    #[inline]
    pub fn poll_desc(&self) -> *mut PollDescriptor {
        self.handle
            .as_ref()
            .map_or(std::ptr::null_mut(), OwnedPollHandle::poll_desc)
    }

    pub fn poll_exit(&self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if self.already_exited {
            return Poll::Ready(Ok(()));
        }
        let Some(handle) = &self.handle else {
            return Poll::Ready(Ok(()));
        };
        let desc = unsafe { &*handle.poll_desc() };
        if (desc.flags.load(Ordering::Acquire) & POLL_DESC_FLAG_PROC_EXITED) != 0 {
            return Poll::Ready(Ok(()));
        }
        match handle.poll_ready_dedup(PollMode::Read, cx) {
            Poll::Ready(res) => Poll::Ready(res),
            Poll::Pending => {
                if (desc.flags.load(Ordering::Acquire) & POLL_DESC_FLAG_PROC_EXITED) != 0 {
                    Poll::Ready(Ok(()))
                } else {
                    Poll::Pending
                }
            }
        }
    }

    #[inline]
    pub const fn already_exited(&self) -> bool {
        self.already_exited
    }
}

#[cfg(not(baml_loom))]
impl BexNetPoller {
    pub fn new() -> io::Result<Self> {
        Ok(Self {
            sys: SysPoller::new()?,
            slab: PollDescriptorSlab::new(),
            active_waiters: AtomicUsize::new(0),
        })
    }

    pub fn global() -> &'static Self {
        unsafe extern "C" fn init_global() -> *mut c_void {
            let poller =
                Box::new(BexNetPoller::new().expect("failed to initialize global BexNetPoller"));
            let ptr = Box::into_raw(poller).cast::<c_void>();
            unsafe { baml_rt_register_net_wait_ops(&raw const GLOBAL_NET_WAIT_OPS) };
            ptr
        }

        let raw =
            unsafe { baml_rt_io_poller_get_or_init(init_global, &raw const GLOBAL_IO_POLLER_OPS) };
        unsafe { &*raw.cast::<Self>() }
    }

    #[inline]
    pub const fn io_poller_ops() -> &'static IoPollerOps {
        &GLOBAL_IO_POLLER_OPS
    }

    #[inline]
    pub const fn net_wait_ops() -> &'static NetWaitOps {
        &GLOBAL_NET_WAIT_OPS
    }

    #[cfg(unix)]
    pub fn register_fd_with_seq(
        &self,
        fd: std::os::fd::RawFd,
    ) -> io::Result<(*mut PollDescriptor, u64)> {
        self.register_fd_interest_with_seq(fd, Interest::ReadWrite)
    }

    #[cfg(unix)]
    pub fn register_fd_interest_with_seq(
        &self,
        fd: std::os::fd::RawFd,
        interest: Interest,
    ) -> io::Result<(*mut PollDescriptor, u64)> {
        let pd_ptr = self.slab.allocate();
        let desc = unsafe { &*pd_ptr };
        let (token, fd_generation) = desc.activate(i64::from(fd), false);
        if let Err(err) = self.sys.register_fd(fd, token, interest) {
            let _ = desc.mark_closed(fd_generation);
            let _ = desc.release_ref_raw();
            desc.reset_for_recycle(&self.active_waiters);
            self.slab.recycle(pd_ptr);
            return Err(err);
        }
        Ok((pd_ptr, fd_generation))
    }

    #[cfg(unix)]
    pub fn register_fd_handle(
        &'static self,
        fd: std::os::fd::RawFd,
        interest: Interest,
    ) -> io::Result<OwnedPollHandle> {
        let (desc, fd_generation) = self.register_fd_interest_with_seq(fd, interest)?;
        Ok(OwnedPollHandle {
            poller: self,
            desc,
            fd_generation,
        })
    }

    #[cfg(unix)]
    pub fn register_fd(&self, fd: std::os::fd::RawFd) -> io::Result<*mut PollDescriptor> {
        self.register_fd_with_seq(fd).map(|(desc, _)| desc)
    }

    #[cfg(windows)]
    pub fn register_fd_with_seq(&self, fd: i64) -> io::Result<(*mut PollDescriptor, u64)> {
        self.register_fd_interest_with_seq(fd, Interest::ReadWrite)
    }

    #[cfg(windows)]
    pub fn register_fd_interest_with_seq(
        &self,
        fd: i64,
        interest: Interest,
    ) -> io::Result<(*mut PollDescriptor, u64)> {
        let pd_ptr = self.slab.allocate();
        let desc = unsafe { &*pd_ptr };
        let (token, fd_generation) = desc.activate(fd, false);
        if let Err(err) = self.sys.register_fd(fd, token, interest) {
            let _ = desc.mark_closed(fd_generation);
            let _ = desc.release_ref_raw();
            desc.reset_for_recycle(&self.active_waiters);
            self.slab.recycle(pd_ptr);
            return Err(err);
        }
        Ok((pd_ptr, fd_generation))
    }

    #[cfg(windows)]
    pub fn register_fd_handle(
        &'static self,
        fd: i64,
        interest: Interest,
    ) -> io::Result<OwnedPollHandle> {
        let (desc, fd_generation) = self.register_fd_interest_with_seq(fd, interest)?;
        Ok(OwnedPollHandle {
            poller: self,
            desc,
            fd_generation,
        })
    }

    #[cfg(windows)]
    pub fn register_fd(&self, fd: i64) -> io::Result<*mut PollDescriptor> {
        self.register_fd_with_seq(fd).map(|(desc, _)| desc)
    }

    pub fn register_proc_exit(&'static self, pid: u32) -> io::Result<ProcExitHandle> {
        let pd_ptr = self.slab.allocate();
        let desc = unsafe { &*pd_ptr };
        let (token, fd_generation) = desc.activate(i64::from(pid), true);
        match self.sys.register_proc_exit(pid, token) {
            Ok(ProcRegOutcome::Registered) => Ok(ProcExitHandle {
                handle: Some(OwnedPollHandle {
                    poller: self,
                    desc: pd_ptr,
                    fd_generation,
                }),
                already_exited: false,
            }),
            Ok(ProcRegOutcome::AlreadyExited) => {
                let _ = desc.mark_closed(fd_generation);
                let _ = desc.release_ref_raw();
                desc.reset_for_recycle(&self.active_waiters);
                self.slab.recycle(pd_ptr);
                Ok(ProcExitHandle {
                    handle: None,
                    already_exited: true,
                })
            }
            Ok(ProcRegOutcome::PidFd(pidfd)) => {
                desc.fd.store(pidfd, Ordering::Release);
                Ok(ProcExitHandle {
                    handle: Some(OwnedPollHandle {
                        poller: self,
                        desc: pd_ptr,
                        fd_generation,
                    }),
                    already_exited: false,
                })
            }
            Err(err) => {
                let _ = desc.mark_closed(fd_generation);
                let _ = desc.release_ref_raw();
                desc.reset_for_recycle(&self.active_waiters);
                self.slab.recycle(pd_ptr);
                Err(err)
            }
        }
    }

    pub fn deregister_and_close_seq(&self, pd_ptr: *mut PollDescriptor, expected_seq: u64) {
        if pd_ptr.is_null() {
            return;
        }
        let desc = unsafe { &*pd_ptr };
        if desc.mark_closed(expected_seq) != CloseOutcome::MarkedClosed {
            return;
        }
        let waiters = desc.drain_on_close(&self.active_waiters);
        for waiter in waiters {
            wake_waiter_direct(waiter);
        }
        self.release_ref(pd_ptr);
    }

    pub fn deregister_and_close(&self, pd_ptr: *mut PollDescriptor) {
        if pd_ptr.is_null() {
            return;
        }
        let seq = unsafe { &*pd_ptr }.fd_generation();
        self.deregister_and_close_seq(pd_ptr, seq);
    }

    #[inline]
    pub fn try_acquire_ref(pd_ptr: *mut PollDescriptor, expected_seq: u64) -> bool {
        if pd_ptr.is_null() {
            return false;
        }
        unsafe { &*pd_ptr }.try_acquire_ref(expected_seq)
    }

    #[inline]
    pub fn release_ref(&self, pd_ptr: *mut PollDescriptor) {
        if pd_ptr.is_null() {
            return;
        }
        let desc = unsafe { &*pd_ptr };
        if desc.release_ref_raw() {
            self.finalize_closed_desc(pd_ptr);
        }
    }

    fn finalize_closed_desc(&self, pd_ptr: *mut PollDescriptor) {
        let desc = unsafe { &*pd_ptr };
        let fd = desc.raw_fd();
        let is_proc = desc.is_proc();

        if fd >= 0 {
            if is_proc {
                #[cfg(target_os = "linux")]
                {
                    let raw_fd = fd as std::os::fd::RawFd;
                    self.sys.deregister_fd(raw_fd);
                    unsafe { libc::close(raw_fd) };
                }
                #[cfg(not(target_os = "linux"))]
                {
                    self.sys.deregister_proc(fd as u32);
                }
            } else {
                #[cfg(unix)]
                {
                    let raw_fd = fd as std::os::fd::RawFd;
                    self.sys.deregister_fd(raw_fd);
                    unsafe { libc::close(raw_fd) };
                }
                #[cfg(windows)]
                {
                    self.sys.deregister_fd(fd);
                }
            }
        }

        let waiters = desc.drain_on_close(&self.active_waiters);
        for waiter in waiters {
            wake_waiter_direct(waiter);
        }
        desc.reset_for_recycle(&self.active_waiters);
        self.slab.recycle(pd_ptr);
    }

    #[inline]
    pub fn prepare_read(pd_ptr: *mut PollDescriptor) -> u64 {
        if pd_ptr.is_null() {
            return 0;
        }
        unsafe { &*pd_ptr }.prepare(PollMode::Read)
    }

    #[inline]
    pub fn prepare_write(pd_ptr: *mut PollDescriptor) -> u64 {
        if pd_ptr.is_null() {
            return 0;
        }
        unsafe { &*pd_ptr }.prepare(PollMode::Write)
    }

    #[inline]
    pub fn poll_read_ready(
        &self,
        pd_ptr: *mut PollDescriptor,
        cx: &mut Context<'_>,
    ) -> Poll<io::Result<()>> {
        if pd_ptr.is_null() {
            return Poll::Ready(Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "null PollDescriptor",
            )));
        }
        unsafe { &*pd_ptr }
            .poll_waker_ready(
                PollMode::Read,
                None,
                None,
                0,
                cx.waker(),
                &self.active_waiters,
            )
            .0
    }

    #[inline]
    pub fn poll_write_ready(
        &self,
        pd_ptr: *mut PollDescriptor,
        cx: &mut Context<'_>,
    ) -> Poll<io::Result<()>> {
        if pd_ptr.is_null() {
            return Poll::Ready(Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "null PollDescriptor",
            )));
        }
        unsafe { &*pd_ptr }
            .poll_waker_ready(
                PollMode::Write,
                None,
                None,
                0,
                cx.waker(),
                &self.active_waiters,
            )
            .0
    }

    #[inline]
    pub fn wait_net_bex_task_try_arm(
        &self,
        pd_ptr: *mut PollDescriptor,
        mode: PollMode,
        task: *mut c_void,
        task_gen: u32,
        gate: BexTaskGate,
    ) -> i64 {
        if pd_ptr.is_null() {
            return -1;
        }
        match unsafe { &*pd_ptr }.try_arm_bex_task(
            mode,
            None,
            task,
            task_gen,
            gate,
            &self.active_waiters,
        ) {
            ArmOutcome::Armed => 0,
            ArmOutcome::AlreadyReady => 1,
            ArmOutcome::Closed => -1,
        }
    }

    #[inline]
    pub fn wait_net_bex_task_cancel(
        &self,
        pd_ptr: *mut PollDescriptor,
        mode: PollMode,
        task: *mut c_void,
        task_gen: u32,
    ) {
        if !pd_ptr.is_null() {
            let _ = unsafe { &*pd_ptr }.cancel_bex_task(
                mode,
                task,
                Some(task_gen),
                &self.active_waiters,
            );
        }
    }

    #[inline]
    pub fn wake(&self) {
        self.sys.wake();
    }

    #[inline]
    pub fn has_waiters(&self) -> bool {
        self.active_waiters.load(Ordering::Acquire) > 0
    }

    #[inline]
    pub fn live_descriptors(&self) -> usize {
        self.slab.live_count()
    }

    pub fn poll_nonblocking(&self, wake_cb: Option<(IoWakeCallbackFn, *mut c_void)>) -> usize {
        self.poll_with_timeout(0, wake_cb)
    }

    pub fn poll_blocking(
        &self,
        timeout_ns: u64,
        wake_cb: Option<(IoWakeCallbackFn, *mut c_void)>,
    ) -> usize {
        self.poll_with_timeout(timeout_ns, wake_cb)
    }

    fn poll_with_timeout(
        &self,
        timeout_ns: u64,
        wake_cb: Option<(IoWakeCallbackFn, *mut c_void)>,
    ) -> usize {
        let mut events = [SysEvent::default(); POLL_BATCH_SIZE];
        let Ok(n) = self.sys.poll(timeout_ns, &mut events) else {
            return 0;
        };

        let mut woken = 0usize;
        for ev in events.iter().take(n) {
            let (slab_idx, event_seq) = unpack_poll_token(ev.token);
            if event_seq == 0 {
                continue;
            }
            let pd_ptr = self.slab.get_by_index(slab_idx);
            if pd_ptr.is_null() {
                continue;
            }
            let desc = unsafe { &*pd_ptr };

            if !desc.try_acquire_ref(event_seq) {
                continue;
            }

            let mut flag_bits = 0u32;
            if ev.error {
                flag_bits |= POLL_DESC_FLAG_EVENT_ERR;
            }
            if ev.read_eof {
                flag_bits |= POLL_DESC_FLAG_READ_EOF;
            }
            if ev.write_eof {
                flag_bits |= POLL_DESC_FLAG_WRITE_EOF;
            }
            if ev.readable && desc.is_proc() {
                flag_bits |= POLL_DESC_FLAG_PROC_EXITED;
            }
            if flag_bits != 0 {
                desc.flags.fetch_or(flag_bits, Ordering::Release);
            }

            let read_waiters = if ev.readable {
                desc.notify(PollMode::Read, &self.active_waiters)
            } else {
                Vec::new()
            };
            let write_waiters = if ev.writable {
                desc.notify(PollMode::Write, &self.active_waiters)
            } else {
                Vec::new()
            };

            self.release_ref(pd_ptr);

            for waiter in read_waiters {
                dispatch_waiter(waiter, wake_cb);
                woken += 1;
            }
            for waiter in write_waiters {
                dispatch_waiter(waiter, wake_cb);
                woken += 1;
            }
        }
        woken
    }
}

#[cfg(not(baml_loom))]
fn dispatch_waiter(waiter: PollWaiter, wake_cb: Option<(IoWakeCallbackFn, *mut c_void)>) {
    match waiter {
        PollWaiter::Waker(waker) => {
            waker.wake();
        }
        PollWaiter::BexTask {
            task,
            expected_gen,
            gate,
        } => {
            if let Some((cb, sched_ctx)) = wake_cb {
                unsafe { cb(sched_ctx, task.cast::<u8>(), expected_gen, gate.raw_ptr()) };
            } else {
                gate.wake_direct(task, expected_gen);
            }
        }
    }
}

#[cfg(not(baml_loom))]
fn wake_waiter_direct(waiter: PollWaiter) {
    match waiter {
        PollWaiter::Waker(waker) => waker.wake(),
        PollWaiter::BexTask {
            task,
            expected_gen,
            gate,
        } => {
            gate.wake_direct(task, expected_gen);
        }
    }
}

#[cfg(not(baml_loom))]
unsafe extern "C" fn c_poll_nonblocking(
    state: *mut c_void,
    wake_cb: IoWakeCallbackFn,
    sched_ctx: *mut c_void,
) -> usize {
    if state.is_null() {
        return 0;
    }
    let poller = unsafe { &*state.cast::<BexNetPoller>() };
    poller.poll_nonblocking(Some((wake_cb, sched_ctx)))
}

#[cfg(not(baml_loom))]
unsafe extern "C" fn c_poll_blocking(
    state: *mut c_void,
    timeout_ns: u64,
    wake_cb: IoWakeCallbackFn,
    sched_ctx: *mut c_void,
) -> usize {
    if state.is_null() {
        return 0;
    }
    let poller = unsafe { &*state.cast::<BexNetPoller>() };
    poller.poll_blocking(timeout_ns, Some((wake_cb, sched_ctx)))
}

#[cfg(not(baml_loom))]
unsafe extern "C" fn c_wake(state: *mut c_void) {
    if !state.is_null() {
        unsafe { &*state.cast::<BexNetPoller>() }.wake();
    }
}

#[cfg(not(baml_loom))]
unsafe extern "C" fn c_has_waiters(state: *mut c_void) -> u8 {
    if state.is_null() {
        return 0;
    }
    u8::from(unsafe { &*state.cast::<BexNetPoller>() }.has_waiters())
}

#[cfg(not(baml_loom))]
unsafe extern "C" fn c_net_wait_try_arm(
    poll_desc: *mut c_void,
    mode: u32,
    task: *mut c_void,
    task_gen: u32,
    wake_gate: *const c_void,
    gate_wake: WakeGateWakeFn,
    gate_drop: WakeGateDropFn,
) -> i64 {
    let poller = BexNetPoller::global();
    let gate = BexTaskGate::from_raw(wake_gate, Some(gate_wake), Some(gate_drop));
    poller.wait_net_bex_task_try_arm(
        poll_desc.cast::<PollDescriptor>(),
        PollMode::from_u32(mode),
        task,
        task_gen,
        gate,
    )
}

#[cfg(not(baml_loom))]
unsafe extern "C" fn c_net_wait_cancel(
    poll_desc: *mut c_void,
    mode: u32,
    task: *mut c_void,
    task_gen: u32,
) {
    let poller = BexNetPoller::global();
    poller.wait_net_bex_task_cancel(
        poll_desc.cast::<PollDescriptor>(),
        PollMode::from_u32(mode),
        task,
        task_gen,
    );
}

#[cfg(not(baml_loom))]
static GLOBAL_IO_POLLER_OPS: IoPollerOps = IoPollerOps {
    poll_nonblocking: c_poll_nonblocking,
    poll_blocking: c_poll_blocking,
    wake: c_wake,
    has_waiters: c_has_waiters,
};

#[cfg(not(baml_loom))]
static GLOBAL_NET_WAIT_OPS: NetWaitOps = NetWaitOps {
    try_arm: c_net_wait_try_arm,
    cancel_wait: c_net_wait_cancel,
};
