//! Service mode: the scheduler's workers stay up and any thread submits root
//! calls, many at once, each with its own cancel token.
//!
//! The executable path (`Scheduler::run_root_task`) is unchanged. A service
//! scheduler never calls it: its workers are started by
//! [`crate::Scheduler::start_service`] and stopped by
//! [`crate::Scheduler::stop_service`].
//!
//! A root call is described by a [`ServiceCall`] attached to a fresh
//! [`BexTask`]. The scheduler calls it at two points, both on a registered
//! worker, outside any task (`current_task` is null), on the worker's own stack:
//!
//! - [`ServiceCall::decode`] on the task's first run, to write the arguments
//!   straight into the GC-scanned `BexTask::root_args`;
//! - [`ServiceCall::finish`] exactly once: when the task completes, when it is
//!   cancelled before it starts, or when `decode` refuses the arguments.
//!
//! Both may allocate on the heap but must never park.

use bex2_heap::OSWorker;
use bex2_heap_types::{exports::TrampolineFn, value::Value};

use crate::task::BexTask;

/// How a service-mode root call ended, as seen by the scheduler.
pub enum ServiceOutcome {
    /// The task ran to completion, or was cancelled before it started. Read the
    /// result from `task.boot_out`, or the thrown value from `task.thrown_value`
    /// when `task.has_exception != 0`. Both slots stay GC-scanned until the
    /// task is freed after `finish` returns.
    Completed,
    /// `decode` refused the argument bytes with this message. The function never ran.
    Refused(String),
}

/// A host request driving one service-mode root call.
///
/// Plain Rust data: the GC never reads it, and the thread that submits it never
/// touches the heap.
pub trait ServiceCall: Send {
    /// A tag for this call, copied to its task and every task it spawns
    /// (`BexTask::call_tag`), so hooks can tell which call a task belongs to.
    fn call_tag(&self) -> u64 {
        0
    }

    /// The C-ABI trampoline of the function to run and its argument count.
    /// Called on the task's first run, on the worker (it may read the heap
    /// without allocating). An error finishes the call as refused.
    fn entry(&mut self, worker: &mut OSWorker) -> Result<(TrampolineFn, usize), String>;

    /// Decodes the argument bytes into `args[0..argc]`, which is pre-filled with
    /// `null` and scanned by the GC (it lives in the task slot).
    ///
    /// Runs on a registered `RUNNING_BAML` worker, outside any task. It may
    /// allocate (and so trigger a collection), but must store every value it
    /// produces into `args` (or the worker's root stack) before the next
    /// allocation, and must never park.
    ///
    /// # Safety
    /// `args` points to `argc` writable, GC-scanned slots.
    unsafe fn decode(
        &mut self,
        worker: &mut OSWorker,
        args: *mut Value,
        argc: usize,
    ) -> Result<(), String>;

    /// Reports the end of the call. Called exactly once per submitted call.
    ///
    /// Runs on a registered `RUNNING_BAML` worker, outside any task. It may read
    /// `task` and allocate, but must never park, and must not unwind.
    ///
    /// # Safety
    /// `task` is the call's live task slot; it is freed right after this returns.
    unsafe fn finish(
        self: Box<Self>,
        worker: &mut OSWorker,
        task: *mut BexTask,
        outcome: ServiceOutcome,
    );
}
