//! What Windows needs to know about a stack: memory for it, and its bounds.
//!
//! Each thread's environment block (TEB) holds the bounds of the stack it runs on. The
//! compiler's stack probe (`__chkstk`) touches all pages from `limit` down to a new
//! frame, and Windows raises an exception only if its frames are between `limit` and
//! `base`. Rust panics are such exceptions. So the bounds have to change with the stack
//! pointer, or a large frame or a caught panic on a task's stack ends the process.

use std::{cell::Cell, ffi::c_void, io, ptr, ptr::NonNull};

use bex2_abi::OSWorker;

use crate::{switch, task::BexTask};

const MEM_COMMIT: u32 = 0x1000;
const MEM_RESERVE: u32 = 0x2000;
const MEM_RELEASE: u32 = 0x8000;
const MEM_RESET: u32 = 0x0008_0000;
const PAGE_NOACCESS: u32 = 0x01;
const PAGE_READWRITE: u32 = 0x04;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn VirtualAlloc(addr: *mut c_void, size: usize, kind: u32, protect: u32) -> *mut c_void;
    fn VirtualFree(addr: *mut c_void, size: usize, kind: u32) -> i32;
    fn VirtualProtect(addr: *mut c_void, size: usize, protect: u32, old: *mut u32) -> i32;
}

/// Zeroed pages. They count towards the system's commit limit at once, and take
/// physical memory once they are touched.
pub(crate) fn map(len: usize) -> io::Result<NonNull<u8>> {
    // SAFETY: a new allocation, wherever the system puts it.
    let base = unsafe {
        VirtualAlloc(
            ptr::null_mut(),
            len,
            MEM_RESERVE | MEM_COMMIT,
            PAGE_READWRITE,
        )
    };
    NonNull::new(base.cast()).ok_or_else(io::Error::last_os_error)
}

/// # Safety
/// `base` must come from [`map`], and nothing may use the pages any more.
pub(crate) unsafe fn unmap(base: NonNull<u8>) {
    // SAFETY: forwarded from the caller.
    unsafe { VirtualFree(base.as_ptr().cast(), 0, MEM_RELEASE) };
}

/// Makes every access to the pages fail.
///
/// # Safety
/// The pages must be part of a [`map`] result, and unused.
pub(crate) unsafe fn forbid_access(base: *mut u8, len: usize) -> io::Result<()> {
    let mut old = 0;
    // SAFETY: forwarded from the caller.
    if unsafe { VirtualProtect(base.cast(), len, PAGE_NOACCESS, &raw mut old) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Tells the system that it need not keep the contents of the pages, which must all come
/// from one call of [`map`].
///
/// # Safety
/// As for [`forbid_access`].
pub(crate) unsafe fn discard(base: *mut u8, len: usize) {
    // SAFETY: forwarded from the caller. The protection is ignored but has to be valid.
    let done = unsafe { VirtualAlloc(base.cast(), len, MEM_RESET, PAGE_READWRITE) };
    debug_assert!(!done.is_null(), "{}", io::Error::last_os_error());
}

/// The bounds of a stack, as the TEB of the thread that runs on it holds them.
#[derive(Clone, Copy)]
struct StackBounds {
    /// End of the stack, where the first frame starts.
    base: usize,
    /// Lowest address that is in use. On the thread's own stack the system lowers it as
    /// the stack grows.
    limit: usize,
    /// Lowest address the stack can grow to.
    allocation: usize,
}

impl StackBounds {
    fn whole(lo: *mut u8, hi: *mut u8) -> Self {
        Self {
            base: hi.addr(),
            limit: lo.addr(),
            allocation: lo.addr(),
        }
    }

    #[allow(clippy::inline_always)]
    #[inline(always)]
    fn current() -> Self {
        let (base, limit, allocation);
        // SAFETY: reads fields of the TEB, which every thread has.
        unsafe {
            #[cfg(target_arch = "x86_64")]
            core::arch::asm!(
                "mov {base}, gs:[0x08]",
                "mov {limit}, gs:[0x10]",
                "mov {allocation}, gs:[0x1478]",
                base = out(reg) base,
                limit = out(reg) limit,
                allocation = out(reg) allocation,
                options(nostack, preserves_flags, readonly),
            );
            #[cfg(target_arch = "aarch64")]
            core::arch::asm!(
                "ldr {base}, [x18, #0x08]",
                "ldr {limit}, [x18, #0x10]",
                "ldr {allocation}, [x18, #0x1478]",
                base = out(reg) base,
                limit = out(reg) limit,
                allocation = out(reg) allocation,
                options(nostack, preserves_flags, readonly),
            );
        }
        Self {
            base,
            limit,
            allocation,
        }
    }

    /// # Safety
    /// The thread must be about to run on the stack with these bounds. Until it does,
    /// or once it has left it, it must not grow its own stack: see [`touch_next_page`].
    #[allow(clippy::inline_always)]
    #[inline(always)]
    unsafe fn install(self) {
        // SAFETY: forwarded from the caller.
        unsafe {
            #[cfg(target_arch = "x86_64")]
            core::arch::asm!(
                "mov gs:[0x08], {base}",
                "mov gs:[0x10], {limit}",
                "mov gs:[0x1478], {allocation}",
                base = in(reg) self.base,
                limit = in(reg) self.limit,
                allocation = in(reg) self.allocation,
                options(nostack, preserves_flags),
            );
            #[cfg(target_arch = "aarch64")]
            core::arch::asm!(
                "str {base}, [x18, #0x08]",
                "str {limit}, [x18, #0x10]",
                "str {allocation}, [x18, #0x1478]",
                base = in(reg) self.base,
                limit = in(reg) self.limit,
                allocation = in(reg) self.allocation,
                options(nostack, preserves_flags),
            );
        }
    }
}

/// Grows the thread's stack by a page if less than that is left. The system does so on
/// first use, but only while the TEB has the bounds of that stack. The few small frames
/// between [`StackBounds::install`] and the switch must therefore not need a new page.
#[allow(clippy::inline_always)]
#[inline(always)]
fn touch_next_page() {
    // SAFETY: reads one byte that is at most one page below the frames in use, which is
    // where a stack may grow to.
    unsafe {
        #[cfg(target_arch = "x86_64")]
        core::arch::asm!("test byte ptr [rsp - 4096], 0", options(nostack, readonly));
        #[cfg(target_arch = "aarch64")]
        core::arch::asm!(
            "sub {at}, sp, #4096",
            "ldrb wzr, [{at}]",
            at = out(reg) _,
            options(nostack, preserves_flags, readonly),
        );
    }
}

thread_local! {
    /// The bounds of the thread's own stack while a task runs on another, kept in the
    /// frame of the innermost [`enter_task`].
    static THREAD_STACK: Cell<*mut StackBounds> = const { Cell::new(ptr::null_mut()) };
}

/// [`switch::enter_task`], with the stack bounds of `task` while it runs.
///
/// # Safety
/// `task` must be suspended, and `worker` must be the running one.
pub(crate) unsafe fn enter_task(worker: *mut OSWorker, task: *mut BexTask) {
    // SAFETY: forwarded from the caller. A suspended task has a stack.
    unsafe {
        let stack = (*task)
            .stack
            .as_ref()
            .expect("a suspended task has a stack");
        let bounds = StackBounds::whole(stack.stack_lo(), stack.stack_hi());
        touch_next_page();
        let mut thread = StackBounds::current();
        let thread = &raw mut thread;
        let outer = THREAD_STACK.replace(thread);
        bounds.install();
        switch::enter_task(worker, task);
        // `call_on_thread_stack` may have changed it.
        thread.read().install();
        THREAD_STACK.set(outer);
    }
}

/// [`switch::call_on_stack`] for Windows.
///
/// # Safety
/// As there.
pub(crate) unsafe fn call_on_stack(
    lo: *mut u8,
    top: *mut u8,
    run: unsafe extern "C" fn(*mut c_void),
    data: *mut c_void,
) {
    touch_next_page();
    let caller = StackBounds::current();
    // SAFETY: forwarded from the caller.
    unsafe {
        StackBounds::whole(lo, top).install();
        switch::switch_and_call(top, run, data);
        caller.install();
    }
}

/// Calls `run(data)` on the stack of the thread, from that of a task.
///
/// # Safety
/// The thread must be running a task, and use its own stack only from `top` up.
pub(crate) unsafe fn call_on_thread_stack(
    top: *mut u8,
    run: unsafe extern "C" fn(*mut c_void),
    data: *mut c_void,
) {
    let thread = THREAD_STACK.get();
    let task = StackBounds::current();
    // SAFETY: forwarded from the caller. `enter_task` is waiting for the task, so its
    // frame is alive.
    unsafe {
        thread.read().install();
        switch::switch_and_call(top, run, data);
        // The stack may have grown.
        thread.write(StackBounds::current());
        task.install();
    }
}
