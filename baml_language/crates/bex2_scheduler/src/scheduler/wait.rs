//! How a task waits, for anything.

use std::{
    ffi::c_void,
    ptr,
    sync::{Arc, atomic::Ordering},
};

use bex2_abi::{
    FUTURE_PENDING, OSWorker, RtPanic, WellKnownClass, array_storage_data_ptr, value_as_raw_ptr,
    value_layout,
};
use bex2_heap_types::{
    ArrayObject, FUTURE_CANCELLED, FUTURE_READY, FutureObject, InstanceObject, ObjectLayout, Value,
};

use super::{
    BexScheduler,
    hooks::{GLOBAL_NATIVE_ASYNC_OPS, NATIVE_ASYNC_DONE, NATIVE_ASYNC_THREW},
    monotonic_now_ns,
};
#[cfg(baml_loom)]
use crate::sync_primitives::fence;
use crate::{
    future::{
        WaiterNode, WaiterTarget, future_link_waiter, future_mark_observed, future_read_settled,
        future_settle_seq, future_status, future_unlink_waiter, value_as_future,
    },
    handles::{
        extract_channel_from_raw, extract_delay_nanos, extract_permit_ticket,
        extract_rust_handle_arc,
    },
    sync::{ChannelRequest, ChannelStatus, WakeList, snapshot_array_len_and_storage},
    sync_primitives::AtomicU64 as TaskState,
    task::{
        ActiveWait, BexTask, BexTaskRef, PARK_OP_ASYNC_AWAIT, PARK_OP_ATOMIC_WAIT,
        PARK_OP_AWAIT_ANY, PARK_OP_AWAIT_SLOW, PARK_OP_CHANNEL_WAIT, PARK_OP_COLLECT_GARBAGE,
        PARK_OP_COMPLETE, PARK_OP_FINALIZER_NEXT, PARK_OP_SEMAPHORE_WAIT, PARK_OP_SLEEP,
        PARK_OP_YIELD, RunItem, TASK_NOTIFIED, TASK_PARKED, TASK_PARKING, TASK_RUNNABLE,
        pack_state_gen, unpack_state_gen,
    },
    timers::{TimerHandle, TimerTarget},
};

impl BexScheduler {
    /// Runs the wait in `task.active_wait`, new or resumed. If it has ended, the
    /// task continues with the outcome. If not, the task is parked or queued, and
    /// may be running on another worker by the time this returns.
    pub(super) fn drive_wait(
        &self,
        slot: Option<usize>,
        worker: &mut OSWorker,
        task: *mut BexTask,
    ) -> StepNext {
        // SAFETY: Exclusive ownership of `task`.
        if !matches!(unsafe { &(*task).active_wait }, ActiveWait::AsyncOp { .. }) {
            return self.poll_until_parked(slot, worker, task);
        }
        // Polling an operation runs code of its own, which counts as a run of the task.
        let ws = slot.map(|s| &self.workers[s]);
        // Another task may have run since this one suspended.
        // SAFETY: Exclusive ownership of `task`.
        #[cfg(stackless)]
        worker.set_top_fp(unsafe { (*task).sp });
        *worker.ext.current_task = task.cast::<c_void>();
        if let Some(ws) = ws {
            self.begin_run(ws);
        }
        let step = self.poll_until_parked(slot, worker, task);
        if let Some(ws) = ws {
            Self::end_run(ws);
        }
        *worker.ext.current_task = ptr::null_mut();
        worker.set_task_stack_limit(ptr::null_mut());
        step
    }

    /// [`Self::drive_wait`] for a task that was woken. Its wait has mostly ended, so
    /// this looks before it makes the task ready to park again.
    pub(super) fn resume_wait(
        &self,
        slot: Option<usize>,
        worker: &mut OSWorker,
        task: *mut BexTask,
    ) -> StepNext {
        // SAFETY: Exclusive ownership of `task`.
        if !matches!(unsafe { &(*task).active_wait }, ActiveWait::AsyncOp { .. })
            && let Some(end) = self.poll_wait(slot, worker, task, 1)
        {
            self.end_wait(worker, task, end);
            return StepNext::ContinueSameTask;
        }
        self.drive_wait(slot, worker, task)
    }

    pub(super) fn poll_until_parked(
        &self,
        slot: Option<usize>,
        worker: &mut OSWorker,
        task: *mut BexTask,
    ) -> StepNext {
        let on_park = || {
            if self.has_telemetry_hooks.load(Ordering::Acquire) {
                let hook = self.telemetry_hooks.lock().unwrap().on_task_park;
                if let Some(f) = hook {
                    f(task);
                }
            }
        };
        // SAFETY: slab tasks never move.
        let state = unsafe { &(*task).state_and_gen };
        let mut polls = 0;
        let poll = || {
            polls += 1;
            self.poll_wait(slot, worker, task, polls)
        };
        match wait_until(state, poll, on_park) {
            None => StepNext::YieldToScheduler,
            Some(WaitEnd::Yielded) => {
                self.yield_run_item(RunItem::from_bex_task(task));
                StepNext::YieldToScheduler
            }
            Some(end) => {
                self.end_wait(worker, task, end);
                StepNext::ContinueSameTask
            }
        }
    }

    /// Registers the wait in `task.active_wait` with what it waits for, unless
    /// that is done, and returns how it ended, if it has. This is call number
    /// `polls` since the task was last resumed.
    ///
    /// Where a wait can be both ready and cancelled, each kind decides which of
    /// them wins. Programs can tell the difference.
    pub(super) fn poll_wait(
        &self,
        slot: Option<usize>,
        worker: &mut OSWorker,
        task: *mut BexTask,
        polls: u32,
    ) -> Option<WaitEnd> {
        let interrupted = Self::is_interrupted(task);
        // SAFETY: Exclusive ownership of `task`.
        let t = unsafe { &mut *task };
        match &mut t.active_wait {
            ActiveWait::SingleFuture => {
                let node = &raw mut t.await_node;
                // SAFETY: `start_await` checked that it is a future. No safepoint is
                // reached until it is last used, so it does not move. `node` is in a
                // slab slot, which never moves.
                unsafe {
                    let fut = value_as_raw_ptr((*node).future).cast::<FutureObject>();
                    if !future_link_waiter(fut, node) {
                        Some(WaitEnd::Settled(fut))
                    } else if !interrupted {
                        None
                    } else if future_unlink_waiter(fut, node) {
                        Some(WaitEnd::Cancelled)
                    } else {
                        Some(WaitEnd::Settled(fut))
                    }
                }
            }
            // Cancellation comes first, so that `all_settled` and `with_timeout` never
            // mistake it for an input's outcome or a deadline.
            ActiveWait::AwaitAny { .. } => {
                let winner = t.await_winner.load(Ordering::SeqCst);
                if interrupted {
                    Some(WaitEnd::Cancelled)
                } else {
                    (winner >= 0).then(|| WaitEnd::Value(Value::int(winner)))
                }
            }
            ActiveWait::Sleep { deadline_ns, timer } => {
                if interrupted {
                    Some(WaitEnd::Cancelled)
                } else if monotonic_now_ns() >= *deadline_ns {
                    Some(WaitEnd::Value(Value::NULL))
                } else {
                    timer.get_or_insert_with(|| self.arm_task_timer(slot, *deadline_ns, task));
                    None
                }
            }
            ActiveWait::Admission { ticket } => {
                if ticket.is_granted() {
                    Some(WaitEnd::Value(Value::NULL))
                } else if interrupted {
                    self.wake_tasks(self.admissions.release(ticket));
                    Some(WaitEnd::Cancelled)
                } else {
                    None
                }
            }
            // Once a peer has completed the wait, that is how it ends.
            ActiveWait::Channel { timer } => {
                let waiter = &t.channel_waiter;
                // SAFETY: this is the waiting task.
                let request = unsafe { waiter.request() }.expect("a channel to wait on");
                let (is_send, deadline_ns) = (request.is_send, request.deadline());
                let stop = if interrupted {
                    Some(ChannelStatus::Cancelled)
                } else {
                    request.is_expired().then_some(ChannelStatus::TimedOut)
                };
                // SAFETY: as above.
                if let Some(outcome) = unsafe { waiter.poll(stop) } {
                    return Some(Self::channel_wait_end(t, is_send, outcome));
                }
                if let Some(deadline_ns) = deadline_ns {
                    timer.get_or_insert_with(|| self.arm_task_timer(slot, deadline_ns, task));
                }
                None
            }
            ActiveWait::AsyncOp { op_ptr } => {
                let op_ptr = *op_ptr;
                if !interrupted && polls > 1 && self.must_stop_polling(slot, polls) {
                    return Some(WaitEnd::Yielded);
                }
                Self::poll_async_op(worker, task, op_ptr, interrupted)
            }
            ActiveWait::FinalizerQueue => self.poll_finalizer_queue(t),
            ActiveWait::FinalizerEpoch { target_epoch } => {
                let target_epoch = *target_epoch;
                self.poll_finalizer_epoch(t, target_epoch, interrupted)
            }
            ActiveWait::None => unreachable!("no wait to poll"),
        }
    }

    /// Clears `task.active_wait`, leaves what it is still registered with, and
    /// makes the task resume with `end`.
    pub(super) fn end_wait(&self, worker: &mut OSWorker, task: *mut BexTask, end: WaitEnd) {
        // SAFETY: Exclusive ownership of `task`.
        let t = unsafe { &mut *task };
        match &mut t.active_wait {
            ActiveWait::SingleFuture => t.await_node.future = Value::NULL,
            ActiveWait::AwaitAny { nodes } => Self::unlink_all(nodes),
            ActiveWait::Sleep {
                timer: Some(timer), ..
            }
            | ActiveWait::Channel { timer: Some(timer) } => {
                self.cancel_timer(*timer);
            }
            _ => {}
        }
        t.active_wait = ActiveWait::None;
        match end {
            // It waited for its semaphores. `run_task_step` starts it, or
            // completes it if it is cancelled.
            _ if !t.has_started => {}
            // SAFETY: `task` has a valid `SwitchFrame`.
            WaitEnd::Value(value) => unsafe { t.set_switch_frame_result(value) },
            // SAFETY: as above.
            WaitEnd::Raw(word) => unsafe { t.set_switch_frame_raw_result(word, 0) },
            WaitEnd::Settled(future) => self.deliver_settled_future(worker, task, future),
            WaitEnd::Threw | WaitEnd::Yielded => {}
            WaitEnd::Cancelled => Self::set_task_cancelled_exception(worker, task),
        }
    }

    #[inline(never)]
    fn unlink_all(nodes: &mut [WaiterNode]) {
        for node in nodes {
            let fut = value_as_raw_ptr(node.future).cast::<FutureObject>();
            // SAFETY: `fut` is valid: no safepoint was reached since the GC last
            // updated `node`.
            unsafe { future_unlink_waiter(fut, node) };
        }
    }

    /// Whether `task` must stop waiting. An abandoned root ignores shields.
    pub(super) fn is_interrupted(task: *mut BexTask) -> bool {
        // SAFETY: slab tasks never move.
        let t = unsafe { &*task };
        t.abandoned || (!t.wait_shielded && t.is_cancelled())
    }

    /// Arms a timer that wakes `task`.
    pub(super) fn arm_task_timer(
        &self,
        slot: Option<usize>,
        deadline_ns: u64,
        task: *mut BexTask,
    ) -> TimerHandle {
        // SAFETY: slab tasks never move.
        let task_gen = unsafe { (*task).generation(Ordering::Acquire) };
        self.arm_timer(slot, deadline_ns, TimerTarget::BexTask { task, task_gen })
    }

    #[allow(
        clippy::inline_always,
        reason = "measured: every task step pays for the call"
    )]
    #[inline(always)]
    pub(super) fn handle_park_op(
        self: &Arc<Self>,
        slot: Option<usize>,
        worker: &mut OSWorker,
        task: *mut BexTask,
        op: u32,
    ) -> StepNext {
        // SAFETY: Exclusive ownership of `task`.
        let t = unsafe { &mut *task };
        t.wait_shielded = t.shielded_depth > 0
            || match op {
                PARK_OP_ASYNC_AWAIT => t.park_extra != 0,
                PARK_OP_CHANNEL_WAIT => t.park_extra & 2 != 0,
                _ => t.park_arg != 0,
            };
        // Sets `active_wait`, unless the wait has ended already.
        let ended = match op {
            PARK_OP_COMPLETE => {
                self.handle_complete(slot, worker, task);
                return StepNext::YieldToScheduler;
            }
            PARK_OP_AWAIT_SLOW => Self::start_await(worker, task),
            PARK_OP_AWAIT_ANY => {
                t.active_wait = Self::start_await_any(t);
                None
            }
            PARK_OP_SLEEP => {
                t.active_wait = Self::start_sleep(t);
                None
            }
            PARK_OP_ASYNC_AWAIT => match std::mem::take(&mut t.park_arg) {
                0 => Some(WaitEnd::Value(Value::NULL)),
                op => {
                    t.active_wait = ActiveWait::AsyncOp {
                        op_ptr: op as *mut c_void,
                    };
                    None
                }
            },
            PARK_OP_YIELD => {
                // SAFETY: `task` has a valid `SwitchFrame`.
                unsafe { t.set_switch_frame_result(Value::NULL) };
                t.set_state(TASK_RUNNABLE, Ordering::Release);
                self.yield_run_item(RunItem::from_bex_task(task));
                return StepNext::YieldToScheduler;
            }
            PARK_OP_ATOMIC_WAIT | PARK_OP_SEMAPHORE_WAIT => Self::start_admission_wait(t),
            PARK_OP_FINALIZER_NEXT => {
                self.finish_cleanup(t);
                t.active_wait = ActiveWait::FinalizerQueue;
                None
            }
            PARK_OP_COLLECT_GARBAGE => self.start_collect_garbage(slot, worker, task),
            PARK_OP_CHANNEL_WAIT => self.start_channel_wait(task),
            other => panic!("bex2_scheduler: unknown ParkOp {other}"),
        };
        match ended {
            None => self.drive_wait(slot, worker, task),
            Some(end) => {
                self.end_wait(worker, task, end);
                StepNext::ContinueSameTask
            }
        }
    }

    #[inline]
    pub(super) fn start_await(worker: &mut OSWorker, task: *mut BexTask) -> Option<WaitEnd> {
        // SAFETY: Exclusive ownership of `task`.
        let t = unsafe { &mut *task };
        let future = std::mem::take(&mut t.park_val0);
        if value_as_future(future).is_none() {
            let cause = t.handling_ctx;
            let (exc, ctx) = worker
                .build_panic_with_cause(RtPanic::UserPanic("await: expected Future value"), cause);
            // SAFETY: `task` is suspended and still exclusively ours.
            unsafe { (*task).set_exception(exc, ctx) };
            return Some(WaitEnd::Threw);
        }
        let target = WaiterTarget::Task {
            task,
            generation: t.generation(Ordering::Acquire),
            first_of: None,
        };
        t.await_node = WaiterNode::new(future, target);
        t.active_wait = ActiveWait::SingleFuture;
        None
    }

    pub(super) fn deliver_settled_future(
        &self,
        worker: &mut OSWorker,
        task: *mut BexTask,
        fut: *mut FutureObject,
    ) {
        // SAFETY: Valid settled `FutureObject`.
        unsafe { future_mark_observed(fut) };
        let (status, val, ctx) = unsafe { future_read_settled(fut) };
        debug_assert_ne!(status, FUTURE_PENDING);
        // SAFETY: `task` is suspended and exclusively ours.
        let t = unsafe { &mut *task };
        if status == FUTURE_READY {
            // SAFETY: as above.
            unsafe { t.set_switch_frame_result(val) };
            return;
        }
        let cause = t.handling_ctx;
        let mark = worker.root_mark();
        let (exc, ctx) = if status == FUTURE_CANCELLED && val.is_null() {
            if ctx.is_null() {
                worker.build_panic_with_cause(RtPanic::Cancelled("task cancelled"), cause)
            } else {
                let r_ctx = worker.push_root(ctx);
                let exc = self.alloc_cancelled_exception(worker);
                (exc, worker.get_root(r_ctx))
            }
        } else if ctx.is_null() {
            let r_val = worker.push_root(val);
            let ctx = worker.build_error_context(val, cause);
            (worker.get_root(r_val), ctx)
        } else {
            (val, ctx)
        };
        worker.pop_roots_to(mark);
        // SAFETY: as above.
        unsafe { (*task).set_exception(exc, ctx) };
    }

    pub(super) fn start_await_any(t: &mut BexTask) -> ActiveWait {
        let task = ptr::from_mut(t);
        let futures_val = std::mem::take(&mut t.park_val0);
        let generation = t.generation(Ordering::Acquire);
        let mut nodes = Vec::new();
        // When several inputs have already settled (their tasks all ran before
        // this one, e.g. timers that expired together), the winner is the one
        // that settled first, not the first in input order.
        let mut first_settled: Option<(u64, i64)> = None;
        if unsafe { value_layout(futures_val) } == Some(ObjectLayout::Array) {
            let arr = value_as_raw_ptr(futures_val).cast::<ArrayObject>();
            // SAFETY: Verified `ObjectLayout::Array`.
            let (len, storage) = unsafe { snapshot_array_len_and_storage(arr) };
            if len > 0 {
                nodes.reserve(len);
                let data = unsafe { array_storage_data_ptr(storage.addr().as_ptr().cast::<u8>()) };
                for (i, index) in (0..len).zip(0_i64..) {
                    let future = unsafe { (*data.add(i)).get_relaxed() };
                    let Some(fut) = value_as_future(future) else {
                        continue;
                    };
                    if unsafe { future_status(fut) } != FUTURE_PENDING {
                        let settled = (unsafe { future_settle_seq(fut) }, index);
                        first_settled = Some(first_settled.map_or(settled, |f| f.min(settled)));
                    }
                    let target = WaiterTarget::Task {
                        task,
                        generation,
                        first_of: Some((&raw const t.await_winner, index)),
                    };
                    nodes.push(WaiterNode::new(future, target));
                }
            }
        }
        let winner = first_settled.map_or(-1, |(_, index)| index);
        t.await_winner.store(winner, Ordering::SeqCst);
        if winner >= 0 {
            nodes.clear();
        }
        for node in &mut nodes {
            let fut = value_as_raw_ptr(node.future).cast::<FutureObject>();
            // SAFETY: `fut` is valid, and `nodes` does not grow or move its
            // elements again before `end_wait` unlinks them.
            if !unsafe { future_link_waiter(fut, node) } {
                // It settled since the scan. Another one may have done so first.
                if let WaiterTarget::Task {
                    first_of: Some((_, index)),
                    ..
                } = node.target
                {
                    let _ = t.await_winner.compare_exchange(
                        -1,
                        index,
                        Ordering::SeqCst,
                        Ordering::SeqCst,
                    );
                }
                break;
            }
        }
        ActiveWait::AwaitAny { nodes }
    }

    pub(super) fn start_sleep(t: &mut BexTask) -> ActiveWait {
        let delay_ns = extract_delay_nanos(std::mem::take(&mut t.park_val0));
        ActiveWait::Sleep {
            deadline_ns: monotonic_now_ns().saturating_add(delay_ns),
            timer: None,
        }
    }

    /// Whether a task whose operation keeps waking itself must let others run.
    pub(super) fn must_stop_polling(&self, slot: Option<usize>, polls: u32) -> bool {
        /// On an `OsThread` nothing else interrupts it.
        const MAX_PINNED_POLLS: u32 = 64;
        match slot {
            Some(slot) => self.should_yield(slot),
            None => polls > MAX_PINNED_POLLS || self.shutdown.load(Ordering::Acquire),
        }
    }

    /// Polls a native asynchronous operation, or drops it if `interrupted`.
    #[inline(never)]
    pub(super) fn poll_async_op(
        worker: &mut OSWorker,
        task: *mut BexTask,
        op_ptr: *mut c_void,
        interrupted: bool,
    ) -> Option<WaitEnd> {
        let ops_ptr = GLOBAL_NATIVE_ASYNC_OPS.load(Ordering::Acquire);
        assert!(
            !ops_ptr.is_null(),
            "baml_rt_async_await invoked before NativeAsyncOps were registered"
        );
        // SAFETY: Registered `'static` `NativeAsyncOps`.
        let ops = unsafe { &*ops_ptr };
        if interrupted {
            // SAFETY: Unlinks `task.active_async_op` in `RUNNING` (preventing any STW GC
            // race on `AsyncRootTable`), then drops the Rust future inside `SAFEPOINT_IN_NATIVE`.
            unsafe { (ops.drop_op)(ptr::from_mut(worker), op_ptr) };
            return Some(WaitEnd::Cancelled);
        }

        // Clear BEFORE polling: `poll` then sees what earlier wakers wrote. One that
        // comes later finds the task parking or parked, and has it polled again.
        unsafe { (*task).io_notified.clear() };

        let mut out_val = Value::NULL;
        // Temporarily transfer `handling_ctx` to `worker.ext.handling_ctx` so any
        // exception raised by `ops.poll` chains `cause = handling_ctx` (and stays
        // uniquely rooted on `worker.ext` during GC).
        worker.ext.handling_ctx = unsafe { std::mem::take(&mut (*task).handling_ctx) };
        // SAFETY: Runs on 8 MiB `worker.scheduler_sp`; `poll` handles its own
        // `enter_native`/`exit_native` around `Future::poll` and allocates GC
        // marshaled return values in `SAFEPOINT_RUNNING` while `task` is rooted.
        let status = unsafe { (ops.poll)(ptr::from_mut(worker), op_ptr, &raw mut out_val) };
        // SAFETY: `task` is non-moving.
        let t = unsafe { &mut *task };
        t.handling_ctx = std::mem::take(&mut worker.ext.handling_ctx);

        match status {
            NATIVE_ASYNC_DONE => Some(WaitEnd::Value(out_val)),
            NATIVE_ASYNC_THREW => {
                t.thrown_value = std::mem::take(&mut worker.ext.thrown_value);
                t.thrown_context = std::mem::take(&mut worker.ext.thrown_context);
                t.has_exception = std::mem::take(&mut worker.ext.has_exception);
                unsafe { t.set_switch_frame_result(Value::NULL) };
                Some(WaitEnd::Threw)
            }
            _ => None,
        }
    }

    /// Waits for the ticket in `park_val0`: that of a `Permit`, or one that
    /// `baml.sync._enter` returned.
    pub(super) fn start_admission_wait(t: &mut BexTask) -> Option<WaitEnd> {
        let held = std::mem::take(&mut t.park_val0);
        let ticket = extract_rust_handle_arc(held).or_else(|| extract_permit_ticket(held));
        let Some(ticket) = ticket else {
            return Some(WaitEnd::Value(Value::NULL));
        };
        t.active_wait = ActiveWait::Admission { ticket };
        None
    }

    /// `PARK_OP_CHANNEL_WAIT`: sends or receives, waiting if necessary.
    #[allow(
        clippy::inline_always,
        reason = "measured: every task step pays for the call"
    )]
    #[inline(always)]
    pub(super) fn start_channel_wait(&self, task: *mut BexTask) -> Option<WaitEnd> {
        // SAFETY: Exclusive runnable ownership of `task`.
        let t = unsafe { &mut *task };
        let value = std::mem::take(&mut t.park_val0);
        let request = ChannelRequest {
            is_send: std::mem::take(&mut t.park_extra) & 1 != 0,
            shielded: t.wait_shielded,
            deadline_ns: std::mem::take(&mut t.park_deadline_ns),
            // SAFETY: as above.
            task: unsafe { BexTaskRef::from_raw(task) },
        };
        // SAFETY: nothing was allocated since the caller stored the pointer.
        let channel = unsafe { extract_channel_from_raw(std::mem::take(&mut t.park_arg)) };

        let outcome = match channel {
            None => Some((ChannelStatus::Closed, Value::NULL)),
            // Waiting is a cancellation checkpoint, but an attempt that is already
            // out of time does not wait.
            Some(_) if !request.is_expired() && Self::is_interrupted(task) => {
                Some((ChannelStatus::Cancelled, Value::NULL))
            }
            Some(channel) => {
                let mut wakes = WakeList::default();
                let heap = &self.runtime.heap;
                let outcome = channel.start(heap, &t.channel_waiter, request, value, &mut wakes);
                self.wake_tasks(wakes);
                outcome
            }
        };
        if let Some(outcome) = outcome {
            return Some(Self::channel_wait_end(t, request.is_send, outcome));
        }
        t.active_wait = ActiveWait::Channel { timer: None };
        None
    }

    pub(super) fn channel_wait_end(
        t: &mut BexTask,
        is_send: bool,
        (status, received): (ChannelStatus, Value),
    ) -> WaitEnd {
        if status == ChannelStatus::Cancelled {
            return WaitEnd::Cancelled;
        }
        t.park_arg = status as usize;
        WaitEnd::Value(if is_send {
            Value::int(status as i64)
        } else {
            received
        })
    }

    pub fn alloc_cancelled_exception(&self, worker: &mut OSWorker) -> Value {
        worker.alloc_panic(RtPanic::Cancelled("task cancelled"))
    }

    pub(super) fn set_task_cancelled_exception(worker: &mut OSWorker, task: *mut BexTask) {
        let cause = unsafe { (*task).handling_ctx };
        let (exc, ctx) = worker.build_panic_with_cause(RtPanic::Cancelled("task cancelled"), cause);
        unsafe { (*task).set_exception(exc, ctx) };
    }

    pub fn is_cancelled_exception(&self, exc: Value) -> bool {
        let Some(cls) = self.runtime.well_known_class(WellKnownClass::Cancelled) else {
            return false;
        };
        if unsafe { value_layout(exc) } == Some(ObjectLayout::Instance)
            && let Some(obj) = exc.as_ptr()
        {
            let inst = unsafe { obj.cast::<InstanceObject>().as_ref() };
            return *inst.class() == cls;
        }
        false
    }
}

/// How a wait ended, and so how the task resumes.
#[derive(Clone, Copy)]
pub(super) enum WaitEnd {
    Value(Value),
    /// With a machine word that is not a `Value`.
    Raw(usize),
    /// This future settled. Nothing was allocated since, so it is still there.
    Settled(*mut FutureObject),
    /// The exception is already set.
    Threw,
    Cancelled,
    /// It has not, but other tasks go first.
    Yielded,
}

/// The task protocol for waiting, on the task's [`BexTask::state_and_gen`].
///
/// Calls `poll` until it returns how the wait ended, and returns that. If the
/// wait has not ended, parks the task and returns `None`: the task then belongs
/// to whoever wakes it, and must not be touched.
///
/// `poll` must register the task with whatever will wake it, and may be called
/// any number of times. The state is set before each call, so a wakeup that
/// comes too late for `poll` to see its cause leads to another call.
///
/// This relies on `SeqCst` here, in [`wake_waiting`], and where `poll` and the waker
/// access the cause without a common lock. loom treats `SeqCst` accesses as `AcqRel`,
/// so it gets a fence in their place, and cannot tell whether they are strong enough.
pub fn wait_until<T>(
    state: &TaskState,
    mut poll: impl FnMut() -> Option<T>,
    on_park: impl Fn(),
) -> Option<T> {
    let (_, task_gen) = unpack_state_gen(state.load(Ordering::Relaxed));
    let parking = pack_state_gen(TASK_PARKING, task_gen);
    let parked = pack_state_gen(TASK_PARKED, task_gen);
    loop {
        state.store(parking, Ordering::SeqCst);
        #[cfg(baml_loom)]
        fence(Ordering::SeqCst);
        if let Some(end) = poll() {
            state.store(pack_state_gen(TASK_RUNNABLE, task_gen), Ordering::Release);
            return Some(end);
        }
        on_park();
        if state
            .compare_exchange(parking, parked, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            return None;
        }
    }
}

/// Wakes the task that waits in [`wait_until`], if its slot still has generation
/// `task_gen`. Returns whether the caller must enqueue it. Otherwise it is not
/// parked, and looks again by itself if it was about to be.
pub fn wake_waiting(state: &TaskState, task_gen: u32) -> bool {
    let parking = pack_state_gen(TASK_PARKING, task_gen);
    let parked = pack_state_gen(TASK_PARKED, task_gen);
    #[cfg(baml_loom)]
    fence(Ordering::SeqCst);
    loop {
        let cur = state.load(Ordering::SeqCst);
        let new = if cur == parked {
            TASK_RUNNABLE
        } else if cur == parking {
            TASK_NOTIFIED
        } else {
            return false;
        };
        let new = pack_state_gen(new, task_gen);
        if state
            .compare_exchange_weak(cur, new, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            return cur == parked;
        }
    }
}

pub(super) enum StepNext {
    ContinueSameTask,
    YieldToScheduler,
}
