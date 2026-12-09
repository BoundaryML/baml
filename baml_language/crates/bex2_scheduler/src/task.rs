//! Non-moving [`BexTask`] slabs, atomic task lifecycle states, [`SwitchFrame`]
//! layouts, and suspended-task Stop-The-World GC root walking.

#[cfg(target_arch = "aarch64")]
use std::mem::size_of;
use std::{
    ffi::c_void,
    mem::{align_of, offset_of},
    ptr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
    },
};

use bex2_abi::{
    AnchorSegment, STACK_MAP_VALUE, VALUE_SIZE, WORD_SIZE, value_from_parts, value_to_parts,
};
use bex2_heap::{RootVisitor, StackMaps};
use bex2_heap_types::Value;

use crate::{
    future::{AwaitAnyGroup, WaiterNode},
    stack::BexTaskStack,
    sync::{AtomicWaitTicket, CancelTokenInner, PermitHold, SemaphoreInner},
};

// ============================================================================
// BexTask Atomic States
// ============================================================================

/// Task slot is in the slab free list and unused.
pub const TASK_FREE: u32 = 0;
/// Task is queued (or about to be queued) to run on an `OSWorker`.
pub const TASK_RUNNABLE: u32 = 1;
/// Task is actively executing on an `OSWorker`.
pub const TASK_RUNNING: u32 = 2;
/// Task has returned to `worker.scheduler_sp` and is registering a waiter / timer / IO op.
pub const TASK_PARKING: u32 = 3;
/// Task is parked waiting for a wakeup (`FutureObject`, timer, semaphore, atomic lock, or IO).
pub const TASK_PARKED: u32 = 4;
/// A concurrent wakeup raced while the task was `TASK_PARKING`; it must self-resume.
pub const TASK_NOTIFIED: u32 = 5;
/// Task completed and is being cleaned up before transitioning back to `TASK_FREE`.
pub const TASK_DEAD: u32 = 6;

/// Packs `(state: u32, generation: u32)` into a single 64-bit word stored in
/// [`BexTask::state_and_gen`] so `Scheduler::wake_task` atomically
/// checks generation and transitions state in one 64-bit CAS (zero TOCTOU / ABA).
#[inline]
pub const fn pack_state_gen(state: u32, generation: u32) -> u64 {
    ((generation as u64) << 32) | (state as u64)
}

/// Unpacks `(state, generation)` from a packed [`BexTask::state_and_gen`] word.
#[inline]
pub const fn unpack_state_gen(packed: u64) -> (u32, u32) {
    #[allow(clippy::cast_possible_truncation)]
    let state = (packed & 0xFFFF_FFFF) as u32;
    #[allow(clippy::cast_possible_truncation)]
    let generation = (packed >> 32) as u32;
    (state, generation)
}

// ============================================================================
// ParkOp Codes (Written by Naked Stubs Before Switching to scheduler_sp)
// ============================================================================

pub const PARK_OP_NONE: u32 = 0;
pub const PARK_OP_COMPLETE: u32 = 1;
pub const PARK_OP_SPAWN_PLAN: u32 = 2;
pub const PARK_OP_SPAWN_SIMPLE: u32 = 3;
pub const PARK_OP_AWAIT_SLOW: u32 = 4;
pub const PARK_OP_AWAIT_ANY: u32 = 5;
pub const PARK_OP_SLEEP: u32 = 6;
pub const PARK_OP_IO_WAIT: u32 = 7;
pub const PARK_OP_YIELD: u32 = 8;
pub const PARK_OP_ATOMIC_WAIT: u32 = 9;
pub const PARK_OP_SEMAPHORE_WAIT: u32 = 10;

// ============================================================================
// Packed Task Handle (stored in FutureObject.task_ptr & returned by Future._id)
// ============================================================================

/// Packs a slab `task_index` (`u32`) and monotonic `generation` (`u32`) into a
/// non-zero 64-bit handle stored in [`bex2_heap_types::FutureObject::task`].
#[inline]
pub const fn pack_task_handle(task_index: u32, generation: u32) -> usize {
    ((generation as usize) << 32) | (task_index as usize)
}

/// Unpacks `(task_index, generation)` from a packed task handle.
#[inline]
pub const fn unpack_task_handle(handle: usize) -> (u32, u32) {
    #[allow(clippy::cast_possible_truncation)]
    let task_index = (handle & 0xFFFF_FFFF) as u32;
    #[allow(clippy::cast_possible_truncation)]
    let generation = (handle >> 32) as u32;
    (task_index, generation)
}

// ============================================================================
// Cross-Platform SwitchFrame Layout (AArch64 Primary: 176 Bytes)
// ============================================================================

/// Exact 176-byte `AArch64` `SwitchFrame` pushed at the top of a suspended
/// `BexTaskStack`.
///
/// `x21` (pinned `*mut OSWorker`) is **NEVER** saved because a suspended
/// `BexTask` may resume on any `OSWorker`.
#[cfg(target_arch = "aarch64")]
#[repr(C, align(16))]
#[derive(Debug, Clone, Copy, Default)]
pub struct SwitchFrame {
    pub saved_fp: usize, // +0   x29
    pub ret_pc: usize,   // +8   x30
    pub x19: usize,      // +16
    pub x20: usize,      // +24
    pub x22: usize,      // +32
    pub x23: usize,      // +40
    pub x24: usize,      // +48
    pub x25: usize,      // +56
    pub x26: usize,      // +64
    pub x27: usize,      // +72
    pub x28: usize,      // +80
    pub res_hdr: usize,  // +88  x0 on resume
    pub res_pay: usize,  // +96  x1 on resume
    pub pad: usize,      // +104 aligns d8..d15 to 16 bytes
    pub d8: u64,         // +112
    pub d9: u64,         // +120
    pub d10: u64,        // +128
    pub d11: u64,        // +136
    pub d12: u64,        // +144
    pub d13: u64,        // +152
    pub d14: u64,        // +160
    pub d15: u64,        // +168
}

#[cfg(target_arch = "aarch64")]
pub const SWITCH_FRAME_SIZE: usize = 176;

#[cfg(target_arch = "aarch64")]
const _: () = {
    assert!(size_of::<SwitchFrame>() == SWITCH_FRAME_SIZE);
    assert!(align_of::<SwitchFrame>() == 16);
    assert!(offset_of!(SwitchFrame, saved_fp) == 0);
    assert!(offset_of!(SwitchFrame, ret_pc) == 8);
    assert!(offset_of!(SwitchFrame, x19) == 16);
    assert!(offset_of!(SwitchFrame, x22) == 32);
    assert!(offset_of!(SwitchFrame, x28) == 80);
    assert!(offset_of!(SwitchFrame, res_hdr) == 88);
    assert!(offset_of!(SwitchFrame, res_pay) == 96);
    assert!(offset_of!(SwitchFrame, d8) == 112);
    assert!(offset_of!(SwitchFrame, d15) == 168);
};

/// Documented `x86_64` `SysV` `SwitchFrame` layout (80 bytes, `r15` NOT saved).
#[cfg(all(target_arch = "x86_64", not(windows)))]
#[repr(C, align(16))]
#[derive(Debug, Clone, Copy, Default)]
pub struct SwitchFrame {
    pub rbx: usize,      // +0
    pub r12: usize,      // +8
    pub r13: usize,      // +16
    pub r14: usize,      // +24
    pub res_hdr: usize,  // +32  rax on resume
    pub res_pay: usize,  // +40  rdx on resume
    pub fp_ctrl: u64,    // +48  mxcsr | x87_fcw
    pub pad: usize,      // +56
    pub saved_fp: usize, // +64  saved rbp
    pub ret_pc: usize,   // +72  return address
}

#[cfg(all(target_arch = "x86_64", not(windows)))]
pub const SWITCH_FRAME_SIZE: usize = 80;

/// Documented `x86_64` Windows MSVC `SwitchFrame` layout (256 bytes, `r15` NOT saved).
#[cfg(all(target_arch = "x86_64", windows))]
#[repr(C, align(16))]
#[derive(Debug, Clone, Copy, Default)]
pub struct SwitchFrame {
    pub xmm: [[u64; 2]; 10], // +0..160   xmm6..xmm15
    pub rbx: usize,          // +160
    pub rdi: usize,          // +168
    pub rsi: usize,          // +176
    pub r12: usize,          // +184
    pub r13: usize,          // +192
    pub r14: usize,          // +200
    pub res_hdr: usize,      // +208
    pub res_pay: usize,      // +216
    pub fp_ctrl: u64,        // +224
    pub pad: usize,          // +232
    pub saved_fp: usize,     // +240
    pub ret_pc: usize,       // +248
}

#[cfg(all(target_arch = "x86_64", windows))]
pub const SWITCH_FRAME_SIZE: usize = 256;

/// Fallback `SwitchFrame` for unsupported architectures (compile-time stub).
#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
#[repr(C, align(16))]
#[derive(Debug, Clone, Copy, Default)]
pub struct SwitchFrame {
    pub saved_fp: usize,
    pub ret_pc: usize,
    pub res_hdr: usize,
    pub res_pay: usize,
}

#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
pub const SWITCH_FRAME_SIZE: usize = size_of::<SwitchFrame>();

impl SwitchFrame {
    /// Writes a BAML [`Value`] into the `(res_hdr, res_pay)` return slot.
    #[inline]
    pub fn set_result(&mut self, val: Value) {
        let (hdr, pay) = value_to_parts(val);
        self.res_hdr = hdr;
        self.res_pay = pay;
    }

    /// Reads the `(res_hdr, res_pay)` return slot as a [`Value`].
    #[inline]
    pub const fn result_value(&self) -> Value {
        value_from_parts(self.res_hdr, self.res_pay)
    }
}

// ============================================================================
// Wait State Held While a BexTask Is Parked
// ============================================================================

/// Active wait registration owned by a parked [`BexTask`] so wakeup or
/// cancellation cleanly releases pooled [`WaiterNode`]s and wait tickets.
pub enum ActiveWait {
    None,
    /// Waiting on a single [`bex2_heap_types::FutureObject`].
    SingleFuture {
        node: *mut WaiterNode,
        shielded: bool,
    },
    /// Waiting on `AwaitAny` across an array of futures.
    AwaitAny {
        group: *mut AwaitAnyGroup,
        nodes: Vec<*mut WaiterNode>,
        shielded: bool,
    },
    /// Waiting on a timer deadline (`baml.sys._sleep`).
    Sleep {
        deadline_ns: u64,
        shielded: bool,
    },
    /// Waiting on a BEP-092 async future (`bex2_io_core`).
    IoWait {
        shielded: bool,
    },
    /// Waiting on a `baml.sync.atomic` ticket.
    AtomicLock {
        ticket: Arc<AtomicWaitTicket>,
        shielded: bool,
    },
    /// Waiting on a `baml.sync.Semaphore` single-permit hold.
    SemaphorePermit {
        hold: Arc<PermitHold>,
        shielded: bool,
    },
    /// Spawned task waiting for multi-semaphore admission before running `body`.
    SpawnSemaphores {
        semaphores: Vec<(Arc<SemaphoreInner>, usize)>,
        admitted: Arc<AtomicBool>,
    },
}

unsafe impl Send for ActiveWait {}

// ============================================================================
// BexTask (128-byte aligned, non-moving slab entry)
// ============================================================================

/// One unit of concurrent BAML execution (`spawn { ... }` or root entry).
///
/// Allocated from non-moving chunked slabs so `*mut BexTask` pointers remain
/// valid for the lifetime of the [`crate::Scheduler`].
#[repr(C, align(128))]
pub struct BexTask {
    // ── Assembly-accessed prefix (pinned offsets below) ───────────────────
    /// Current saved stack pointer pointing to [`SwitchFrame`] when suspended (+0).
    pub sp: usize,
    /// Pending `PARK_OP_*` written by naked stubs before switching to `scheduler_sp` (+8).
    pub park_op: u32,
    /// Active nesting depth of `BasicBlock::shielded` (`defer`) blocks (+12).
    pub shielded_depth: u32,
    /// First `Value` argument passed into a naked parking stub (GC-traced!) (+16).
    pub park_val0: Value,
    /// Extra 64-bit scalar argument (shielded flag, packed Plan slots, or raw IO op ptr) (+32).
    pub park_arg: usize,
    /// Second scalar argument (used by `baml_rt_io_wait` for shielded flag) (+40).
    pub park_extra: usize,
    /// Boot `TrampolineFn` pointer invoked by `baml_rt_task_boot_trampoline` (+48).
    pub boot_fn: usize,
    /// Boot `args_ptr` passed to `boot_fn` (+56).
    pub boot_args_ptr: usize,
    /// Boot `arg_count` passed to `boot_fn` (+64).
    pub boot_arg_count: usize,
    /// Sentinel frame pointer at the top of `BexTaskStack` (+72).
    pub boot_fp: usize,
    /// Boot return `Value` written by `TrampolineFn` (GC-traced!) (+80).
    pub boot_out: Value,
    /// Boot receiver `Value` for `BoundMethodObject` entries (GC-traced!) (+96).
    pub boot_receiver: Value,

    // ── Scheduler & GC-traced Rust fields ─────────────────────────────────
    /// Packed atomic `(state: u32, generation: u32)` preventing TOCTOU / ABA in `wake_task`.
    pub state_and_gen: AtomicU64,
    /// Dense slab index (`0..slab_capacity`).
    pub slab_index: u32,
    /// Set to `true` when an external BEP-092 async waker (`bex2_io_core`) wakes this task.
    pub io_notified: AtomicBool,
    /// `true` once `enter_task` has run at least once (for cancel-before-start semantics).
    pub has_started: bool,
    /// `true` iff `self.sp` currently points to a valid `SwitchFrame` (task is NOT on CPU).
    pub has_switch_frame: bool,
    /// `true` for the root entry task (8 MiB stack, notifies root completion condvar).
    pub is_root: bool,
    /// `true` if `SwitchFrame.(res_hdr, res_pay)` holds a valid GC-traced [`Value`].
    pub switch_frame_has_result_value: bool,
    /// Generational Minor-GC suspended-stack filter (`2` = ran or result updated
    /// since last GC; `1` = scanned once while parked and may still hold age-0
    /// Nursery pointers; `0` = all reachable stack pointers have been promoted
    /// to Old-Gen/LOS, so Minor GC can skip walking this parked stack).
    pub gc_nursery_dirty: AtomicU8,
    /// Monotonic timestamp (ns) when this task last parked (for `bex2_telemetry`).
    pub parked_at: u64,
    /// Optional per-task `bex2_telemetry` state pointer (null when telemetry is off).
    pub telemetry_state: *mut c_void,
    /// Live `*mut OSWorker` currently executing this task (`null` when suspended).
    pub current_worker: *mut c_void,
    /// Saved `OSWorkerHeader.anchor_head` while this task is suspended.
    pub saved_anchor_head: *mut AnchorSegment,
    /// Cached stack limit (`stack_lo + RUNTIME_STACK_RESERVE`) for `OSWorkerHeader.stack_limit`.
    pub stack_limit: *mut u8,
    /// Guard-paged stack mapping owned by this task while active.
    pub stack: Option<BexTaskStack>,
    /// `FutureObject` settled when this task completes (`Value::NULL` for root task).
    pub future: Value,
    /// Entry callable `Value` (`ClosureObject`, `RawFunctionObject`, `BoundMethodObject`).
    pub entry: Value,
    /// Saved exception value while suspended (or final uncaught exception for root task).
    pub thrown_value: Value,
    /// Saved exception context while suspended.
    pub thrown_context: Value,
    /// Non-zero when a pending exception must be delivered upon resuming.
    pub has_exception: u64,
    /// Saved `WorkerRuntimeHeader::handling_ctx` while suspended (GC-traced).
    pub handling_ctx: Value,
    /// Saved `WorkerRuntimeHeader::transfer_target` while suspended (GC-traced).
    pub transfer_target: Value,
    /// Saved `WorkerRuntimeHeader::transfer_ctx` while suspended (GC-traced).
    pub transfer_ctx: Value,
    /// This task's implicit cancellation token (linked to parent unless `plan.root == true`).
    pub cancel_token: Option<Arc<CancelTokenInner>>,
    /// Semaphores held for the lifetime of this task (`Plan.semaphores`).
    pub held_semaphores: Vec<(Arc<SemaphoreInner>, usize)>,
    /// Identity IDs currently held by this task via `baml.sync.atomic` (for cleanup on unwind).
    pub held_atomic_locks: Vec<u32>,
    /// Active wait registration while parked.
    pub active_wait: ActiveWait,
    /// Intrusive head of active BEP-092 `NativeAsyncOp`s owning `AsyncRoot` slots for this task
    /// (unconditionally GC-traced in Step 1 of `visit_single_task_roots`, `NB-85`).
    pub active_async_op: *mut c_void,
    /// Synchronizes `Future.cancel()` / `CancelToken` lookups with task completion/recycling.
    pub meta_lock: Mutex<()>,
    /// Intrusive free-list pointer used ONLY when `state == TASK_FREE`.
    pub next_free: *mut BexTask,
}

unsafe impl Send for BexTask {}
unsafe impl Sync for BexTask {}

// Compile-time pinned byte offsets used by naked assembly in `switch.rs`.
pub const BEX_TASK_SP_OFFSET: usize = offset_of!(BexTask, sp);
pub const BEX_TASK_PARK_OP_OFFSET: usize = offset_of!(BexTask, park_op);
pub const BEX_TASK_SHIELDED_DEPTH_OFFSET: usize = offset_of!(BexTask, shielded_depth);
pub const BEX_TASK_PARK_VAL0_HDR_OFFSET: usize = offset_of!(BexTask, park_val0);
pub const BEX_TASK_PARK_VAL0_PAY_OFFSET: usize = offset_of!(BexTask, park_val0) + WORD_SIZE;
pub const BEX_TASK_PARK_ARG_OFFSET: usize = offset_of!(BexTask, park_arg);
pub const BEX_TASK_PARK_EXTRA_OFFSET: usize = offset_of!(BexTask, park_extra);
pub const BEX_TASK_BOOT_FN_OFFSET: usize = offset_of!(BexTask, boot_fn);
pub const BEX_TASK_BOOT_ARGS_PTR_OFFSET: usize = offset_of!(BexTask, boot_args_ptr);
pub const BEX_TASK_BOOT_ARG_COUNT_OFFSET: usize = offset_of!(BexTask, boot_arg_count);
pub const BEX_TASK_BOOT_FP_OFFSET: usize = offset_of!(BexTask, boot_fp);
pub const BEX_TASK_BOOT_OUT_OFFSET: usize = offset_of!(BexTask, boot_out);
pub const BEX_TASK_CURRENT_WORKER_OFFSET: usize = offset_of!(BexTask, current_worker);

const _: () = {
    assert!(align_of::<BexTask>() == 128);
    assert!(BEX_TASK_SP_OFFSET == 0);
    assert!(BEX_TASK_PARK_OP_OFFSET == 8);
    assert!(BEX_TASK_SHIELDED_DEPTH_OFFSET == 12);
    assert!(BEX_TASK_PARK_VAL0_HDR_OFFSET == 16);
    assert!(BEX_TASK_PARK_VAL0_PAY_OFFSET == 24);
    assert!(BEX_TASK_PARK_ARG_OFFSET == 32);
    assert!(BEX_TASK_PARK_EXTRA_OFFSET == 40);
    assert!(BEX_TASK_BOOT_FN_OFFSET == 48);
    assert!(BEX_TASK_BOOT_ARGS_PTR_OFFSET == 56);
    assert!(BEX_TASK_BOOT_ARG_COUNT_OFFSET == 64);
    assert!(BEX_TASK_BOOT_FP_OFFSET == 72);
    assert!(BEX_TASK_BOOT_OUT_OFFSET == 80);
};

impl BexTask {
    fn new_free(slab_index: u32) -> Self {
        Self {
            sp: 0,
            park_op: PARK_OP_NONE,
            shielded_depth: 0,
            park_val0: Value::NULL,
            park_arg: 0,
            park_extra: 0,
            boot_fn: 0,
            boot_args_ptr: 0,
            boot_arg_count: 0,
            boot_fp: 0,
            boot_out: Value::NULL,
            boot_receiver: Value::NULL,
            state_and_gen: AtomicU64::new(pack_state_gen(TASK_FREE, 1)),
            slab_index,
            io_notified: AtomicBool::new(false),
            has_started: false,
            has_switch_frame: false,
            is_root: false,
            switch_frame_has_result_value: false,
            gc_nursery_dirty: AtomicU8::new(2),
            parked_at: 0,
            telemetry_state: ptr::null_mut(),
            current_worker: ptr::null_mut(),
            saved_anchor_head: ptr::null_mut(),
            stack_limit: ptr::null_mut(),
            stack: None,
            future: Value::NULL,
            entry: Value::NULL,
            thrown_value: Value::NULL,
            thrown_context: Value::NULL,
            has_exception: 0,
            handling_ctx: Value::NULL,
            transfer_target: Value::NULL,
            transfer_ctx: Value::NULL,
            cancel_token: None,
            held_semaphores: Vec::new(),
            held_atomic_locks: Vec::new(),
            active_wait: ActiveWait::None,
            active_async_op: ptr::null_mut(),
            meta_lock: Mutex::new(()),
            next_free: ptr::null_mut(),
        }
    }

    /// Loads the packed `(state, generation)` atomically.
    #[inline]
    pub fn state_and_gen(&self, order: Ordering) -> (u32, u32) {
        unpack_state_gen(self.state_and_gen.load(order))
    }

    /// Loads the current atomic lifecycle state (`TASK_FREE..TASK_DEAD`).
    #[inline]
    pub fn state(&self, order: Ordering) -> u32 {
        self.state_and_gen(order).0
    }

    /// Loads the current monotonic generation of this slab slot.
    #[inline]
    pub fn generation(&self, order: Ordering) -> u32 {
        self.state_and_gen(order).1
    }

    /// Updates only the lifecycle state bits while preserving the current generation.
    ///
    /// Caller must hold exclusive state-transition ownership of this task (or be
    /// reverting out of `TASK_PARKING` before `commit_park` succeeds).
    #[inline]
    pub fn set_state(&self, new_state: u32, order: Ordering) {
        let cur_gen = self.generation(Ordering::Relaxed);
        self.state_and_gen
            .store(pack_state_gen(new_state, cur_gen), order);
    }

    /// Returns the packed `(slab_index, generation)` handle for this task.
    #[inline]
    pub fn handle(&self) -> usize {
        pack_task_handle(self.slab_index, self.generation(Ordering::Acquire))
    }

    /// Returns `true` if this task's cancel token has fired.
    #[inline]
    pub fn is_cancelled(&self) -> bool {
        self.cancel_token
            .as_ref()
            .is_some_and(|tok| tok.is_cancelled())
    }

    /// Writes `val` into the active `SwitchFrame.(res_hdr, res_pay)` return slot.
    ///
    /// # Safety
    /// `self.has_switch_frame` must be `true` and `self.sp` must point to a valid
    /// [`SwitchFrame`] on `self.stack`.
    #[inline]
    pub unsafe fn set_switch_frame_result(&mut self, val: Value) {
        debug_assert!(self.has_switch_frame && self.sp != 0);
        let frame = unsafe { &mut *(self.sp as *mut SwitchFrame) };
        frame.set_result(val);
        self.switch_frame_has_result_value = true;
        self.gc_nursery_dirty.store(2, Ordering::Relaxed);
    }

    /// Initializes `self.stack` with a sentinel frame record and initial
    /// [`SwitchFrame`] targeting `boot_trampoline_pc`.
    pub fn init_stack(&mut self, stack: BexTaskStack, boot_trampoline_pc: usize) {
        let stack_hi = stack.stack_hi() as usize;
        let stack_limit = stack.stack_limit();
        debug_assert!(stack_hi.is_multiple_of(16));

        // 16-byte sentinel frame record `[saved_fp = 0, saved_lr = 0]` at `stack_hi - 16`.
        let boot_fp = stack_hi - 16;
        unsafe {
            *(boot_fp as *mut usize) = 0;
            *((boot_fp + WORD_SIZE) as *mut usize) = 0;
        }

        // Initial SwitchFrame immediately below the sentinel record.
        let frame_sp = boot_fp - SWITCH_FRAME_SIZE;
        debug_assert!(frame_sp.is_multiple_of(16));
        #[allow(unused_mut)]
        let mut frame = SwitchFrame {
            saved_fp: boot_fp,
            ret_pc: boot_trampoline_pc,
            ..SwitchFrame::default()
        };
        #[cfg(target_arch = "aarch64")]
        {
            frame.x19 = ptr::from_mut(self) as usize;
        }
        unsafe {
            ptr::write(frame_sp as *mut SwitchFrame, frame);
        }

        self.sp = frame_sp;
        self.boot_fp = boot_fp;
        self.stack_limit = stack_limit;
        self.stack = Some(stack);
        self.has_switch_frame = true;
        self.switch_frame_has_result_value = false;
        self.gc_nursery_dirty.store(2, Ordering::Relaxed);
    }

    /// Resets all per-invocation fields before returning this slab slot to the free list.
    pub fn reset_for_reuse(&mut self) {
        self.sp = 0;
        self.park_op = PARK_OP_NONE;
        self.shielded_depth = 0;
        self.park_val0 = Value::NULL;
        self.park_arg = 0;
        self.park_extra = 0;
        self.boot_fn = 0;
        self.boot_args_ptr = 0;
        self.boot_arg_count = 0;
        self.boot_fp = 0;
        self.boot_out = Value::NULL;
        self.boot_receiver = Value::NULL;
        self.io_notified.store(false, Ordering::Relaxed);
        self.has_started = false;
        self.has_switch_frame = false;
        self.is_root = false;
        self.switch_frame_has_result_value = false;
        self.gc_nursery_dirty.store(2, Ordering::Relaxed);
        self.parked_at = 0;
        self.telemetry_state = ptr::null_mut();
        self.current_worker = ptr::null_mut();
        self.saved_anchor_head = ptr::null_mut();
        self.stack_limit = ptr::null_mut();
        self.future = Value::NULL;
        self.entry = Value::NULL;
        self.thrown_value = Value::NULL;
        self.thrown_context = Value::NULL;
        self.has_exception = 0;
        self.handling_ctx = Value::NULL;
        self.transfer_target = Value::NULL;
        self.transfer_ctx = Value::NULL;
        self.cancel_token = None;
        self.held_semaphores.clear();
        self.held_atomic_locks.clear();
        self.active_wait = ActiveWait::None;
        self.active_async_op = ptr::null_mut();
    }
}

// ============================================================================
// Non-Moving BexTask Chunked Slabs (256 Tasks Per Slab)
// ============================================================================

/// Number of [`BexTask`]s per non-moving heap chunk.
pub const TASKS_PER_SLAB: usize = 256;

struct SlabState {
    slabs: Vec<Box<[BexTask; TASKS_PER_SLAB]>>,
    free_head: *mut BexTask,
}

unsafe impl Send for SlabState {}

/// Non-moving slab allocator for [`BexTask`]s with intrusive free list.
///
/// Once allocated, a `Box<[BexTask; 256]>` is never reallocated or moved, so
/// `*mut BexTask` pointers remain valid for the entire lifetime of the slab.
pub struct BexTaskSlab {
    inner: Mutex<SlabState>,
}

unsafe impl Send for BexTaskSlab {}
unsafe impl Sync for BexTaskSlab {}

impl BexTaskSlab {
    /// Creates an empty slab allocator (first chunk allocates lazily on demand).
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(SlabState {
                slabs: Vec::new(),
                free_head: ptr::null_mut(),
            }),
        }
    }

    /// Allocates a [`BexTask`] slot in `TASK_RUNNABLE` state with a fresh generation.
    pub fn allocate(&self) -> *mut BexTask {
        let mut guard = self.inner.lock().unwrap();
        if guard.free_head.is_null() {
            let base_idx = u32::try_from(guard.slabs.len() * TASKS_PER_SLAB)
                .expect("BexTask slab index overflow");
            let mut chunk: Box<[BexTask; TASKS_PER_SLAB]> = Box::new(std::array::from_fn(|i| {
                BexTask::new_free(base_idx + u32::try_from(i).unwrap())
            }));
            // Link chunk entries into the intrusive free list in forward order.
            for i in (0..TASKS_PER_SLAB).rev() {
                let ptr = &raw mut chunk[i];
                unsafe { (*ptr).next_free = guard.free_head };
                guard.free_head = ptr;
            }
            guard.slabs.push(chunk);
        }

        let task_ptr = guard.free_head;
        debug_assert!(!task_ptr.is_null());
        unsafe {
            guard.free_head = (*task_ptr).next_free;
            (*task_ptr).next_free = ptr::null_mut();
            let (_, prev_gen) = (*task_ptr).state_and_gen(Ordering::Relaxed);
            let next_gen = prev_gen.wrapping_add(1).max(1);
            (*task_ptr)
                .state_and_gen
                .store(pack_state_gen(TASK_RUNNABLE, next_gen), Ordering::Release);
        }
        task_ptr
    }

    /// Returns a `TASK_DEAD` slot back to the free list (transitioning `TASK_DEAD -> TASK_FREE`).
    ///
    /// # Safety
    /// Caller must hold exclusive ownership of `task` (`state == TASK_DEAD`),
    /// after releasing its stack and resetting all task fields.
    pub unsafe fn free(&self, task: *mut BexTask) {
        debug_assert!(!task.is_null());
        let mut guard = self.inner.lock().unwrap();
        unsafe {
            let _meta = (*task).meta_lock.lock().unwrap();
            let (_, prev_gen) = (*task).state_and_gen(Ordering::Relaxed);
            let next_gen = prev_gen.wrapping_add(1).max(1);
            (*task).reset_for_reuse();
            (*task)
                .state_and_gen
                .store(pack_state_gen(TASK_FREE, next_gen), Ordering::Release);
            (*task).next_free = guard.free_head;
        }
        guard.free_head = task;
    }

    /// Looks up a `*mut BexTask` by its dense `slab_index` (returns null if out of range).
    pub fn get_by_index(&self, slab_index: u32) -> *mut BexTask {
        let guard = self.inner.lock().unwrap();
        let idx = slab_index as usize;
        let slab_idx = idx / TASKS_PER_SLAB;
        let elem_idx = idx % TASKS_PER_SLAB;
        let Some(slab) = guard.slabs.get(slab_idx) else {
            return ptr::null_mut();
        };
        (&raw const slab[elem_idx]).cast_mut()
    }

    /// Visits every active (non-`TASK_FREE`) [`BexTask`] during Stop-The-World GC.
    ///
    /// # Safety
    /// Must ONLY be called during Stop-The-World GC while all `OSWorker`s are stopped.
    pub unsafe fn visit_gc_roots(&self, stack_maps: &StackMaps, visitor: &mut dyn RootVisitor) {
        // Safe to lock during STW: no worker holds `inner` across a safepoint or allocation.
        let guard = self.inner.lock().unwrap();
        for slab in &guard.slabs {
            for i in 0..TASKS_PER_SLAB {
                let task = (&raw const slab[i]).cast_mut();
                let state = unsafe { (*task).state(Ordering::Relaxed) };
                if state == TASK_FREE {
                    continue;
                }
                unsafe { visit_single_task_roots(task, stack_maps, visitor) };
            }
        }
    }
}

impl Default for BexTaskSlab {
    fn default() -> Self {
        Self::new()
    }
}

/// Walks all GC roots owned by a single non-`TASK_FREE` [`BexTask`].
unsafe fn visit_single_task_roots(
    task: *mut BexTask,
    stack_maps: &StackMaps,
    visitor: &mut dyn RootVisitor,
) {
    unsafe {
        // 1. Always visit task-owned heap Values (even for `TASK_RUNNING` or `TASK_DEAD`
        // tasks, because `future`, `entry`, `boot_out`, `boot_receiver`, `park_val0`, and
        // `thrown_{value,context}` live on `BexTask`; `thrown_*` are cleared on `BexTask`
        // while actively running on an `OSWorker`).
        visitor.visit_value(&raw mut (*task).future, false);
        visitor.visit_value(&raw mut (*task).entry, false);
        visitor.visit_value(&raw mut (*task).park_val0, false);
        visitor.visit_value(&raw mut (*task).boot_out, false);
        visitor.visit_value(&raw mut (*task).boot_receiver, false);
        visitor.visit_value(&raw mut (*task).thrown_value, false);
        visitor.visit_value(&raw mut (*task).thrown_context, false);
        visitor.visit_value(&raw mut (*task).handling_ctx, false);
        visitor.visit_value(&raw mut (*task).transfer_target, false);
        visitor.visit_value(&raw mut (*task).transfer_ctx, false);
        bex2_abi::visit_active_async_op_roots((*task).active_async_op, visitor);

        // 2. Only walk suspended stack frames when the task is NOT actively executing on
        // an `OSWorker` (`has_switch_frame == true`). (For actively executing tasks,
        // `SafepointCoordinator` walks `worker.header.anchor_head` directly.)
        if !(*task).has_switch_frame {
            return;
        }

        // Generational Minor-GC fast skip: if this suspended task has already had
        // all of its Nursery stack pointers promoted (`gc_nursery_dirty == 0`) and
        // has not resumed since, its stack contains zero Nursery references.
        let dirty = (*task).gc_nursery_dirty.load(Ordering::Relaxed);
        if visitor.is_minor_gc() && dirty == 0 {
            #[cfg(feature = "gc_verifier")]
            verify_parked_task_has_no_nursery_refs(task, stack_maps, visitor);
            return;
        }

        let sp = (*task).sp;
        if sp == 0 {
            return;
        }

        let frame = &mut *(sp as *mut SwitchFrame);

        // Forward `SwitchFrame.(res_hdr, res_pay)` when carrying a return Value.
        if (*task).switch_frame_has_result_value {
            let mut val = frame.result_value();
            visitor.visit_value(&raw mut val, false);
            frame.set_result(val);
        }

        // Determine the frame-pointer bound for the topmost compiled segment.
        let top_seg = (*task).saved_anchor_head;
        let top_stop_fp = if !top_seg.is_null() {
            (*top_seg).stop_fp
        } else {
            (*task).boot_fp
        };

        // Walk the topmost compiled BAML segment starting from the `SwitchFrame`
        // caller `(sp = task.sp + SWITCH_FRAME_SIZE, pc = frame.ret_pc, fp = frame.saved_fp)`.
        walk_compiled_segment(
            stack_maps,
            sp + SWITCH_FRAME_SIZE,
            frame.ret_pc,
            frame.saved_fp,
            top_stop_fp,
            visitor,
        );

        // If nested inside indirect calls (`lower_indirect_call` -> `TrampolineFn`),
        // also walk every outer `AnchorSegment` linked from `saved_anchor_head.prev`.
        if !top_seg.is_null() {
            let mut seg = (*top_seg).prev.cast_const();
            while !seg.is_null() {
                walk_compiled_segment(
                    stack_maps,
                    (*seg).anchor_sp,
                    (*seg).anchor_pc,
                    (*seg).anchor_fp,
                    (*seg).stop_fp,
                    visitor,
                );
                seg = (*seg).prev.cast_const();
            }
        }

        // Update generational nursery-dirty countdown for this suspended stack:
        // - Major GC promotes ALL Nursery objects to Old-Gen (`-> 0`).
        // - Minor GC promotes objects older than `age_mark`, so after 2 Minor GCs
        //   without running (`2 -> 1 -> 0`), zero Nursery pointers remain.
        if visitor.is_minor_gc() {
            (*task)
                .gc_nursery_dirty
                .store(dirty.saturating_sub(1), Ordering::Relaxed);
        } else {
            (*task).gc_nursery_dirty.store(0, Ordering::Relaxed);
        }
    }
}

/// Read-only `gc_verifier` check that proves a skipped suspended [`BexTask`]
/// (`gc_nursery_dirty == 0`) truly contains zero Nursery pointers in its
/// `SwitchFrame` or compiled stack frames.
#[cfg(feature = "gc_verifier")]
unsafe fn verify_parked_task_has_no_nursery_refs(
    task: *mut BexTask,
    stack_maps: &StackMaps,
    parent_visitor: &dyn RootVisitor,
) {
    struct VerifyNoNurseryVisitor<'a> {
        parent: &'a dyn RootVisitor,
        slab_index: u32,
    }
    impl RootVisitor for VerifyNoNurseryVisitor<'_> {
        unsafe fn visit_word(&mut self, slot: *mut usize) {
            let addr = unsafe { *slot };
            assert!(
                !self.parent.is_nursery_addr(addr),
                "gc_verifier: skipped BexTask(slab={}) with gc_nursery_dirty==0 still holds Nursery word pointer {addr:#x} at {slot:p}!",
                self.slab_index,
            );
        }

        unsafe fn visit_value(&mut self, slot: *mut Value, _in_frame: bool) {
            let val = unsafe { *slot };
            if let Some(obj) = val.as_ptr() {
                let addr = obj.addr().as_ptr() as usize;
                assert!(
                    !self.parent.is_nursery_addr(addr),
                    "gc_verifier: skipped BexTask(slab={}) with gc_nursery_dirty==0 still holds Nursery Value pointer {addr:#x} at {slot:p}!",
                    self.slab_index,
                );
            }
        }
    }

    unsafe {
        let sp = (*task).sp;
        if sp == 0 {
            return;
        }
        let mut checker = VerifyNoNurseryVisitor {
            parent: parent_visitor,
            slab_index: (*task).slab_index,
        };
        let frame = &*(sp as *const SwitchFrame);
        if (*task).switch_frame_has_result_value {
            let mut val = frame.result_value();
            checker.visit_value(&raw mut val, false);
        }
        let top_seg = (*task).saved_anchor_head;
        let top_stop_fp = if !top_seg.is_null() {
            (*top_seg).stop_fp
        } else {
            (*task).boot_fp
        };
        walk_compiled_segment(
            stack_maps,
            sp + SWITCH_FRAME_SIZE,
            frame.ret_pc,
            frame.saved_fp,
            top_stop_fp,
            &mut checker,
        );
        if !top_seg.is_null() {
            let mut seg = (*top_seg).prev.cast_const();
            while !seg.is_null() {
                walk_compiled_segment(
                    stack_maps,
                    (*seg).anchor_sp,
                    (*seg).anchor_pc,
                    (*seg).anchor_fp,
                    (*seg).stop_fp,
                    &mut checker,
                );
                seg = (*seg).prev.cast_const();
            }
        }
    }
}

/// Walks one contiguous chain of compiled BAML frames from `(sp, pc, fp)` up to `stop_fp`.
unsafe fn walk_compiled_segment(
    stack_maps: &StackMaps,
    mut sp: usize,
    mut pc: usize,
    mut fp: usize,
    stop_fp: usize,
    visitor: &mut dyn RootVisitor,
) {
    if fp == 0 {
        return;
    }
    while fp != 0 && fp != stop_fp {
        if let Some(entries) = stack_maps.slots(pc) {
            for &entry in entries {
                let entry = entry as usize;
                if entry & STACK_MAP_VALUE == 0 {
                    unsafe { visitor.visit_word((sp + entry) as *mut usize) };
                } else {
                    unsafe {
                        visitor.visit_value((sp + (entry & !STACK_MAP_VALUE)) as *mut Value, true);
                    }
                }
            }
        }
        sp = fp + 2 * WORD_SIZE;
        pc = unsafe { *((fp + WORD_SIZE) as *const usize) };
        fp = unsafe { *(fp as *const usize) };
    }
}

const _: () = assert!(VALUE_SIZE == 16);
