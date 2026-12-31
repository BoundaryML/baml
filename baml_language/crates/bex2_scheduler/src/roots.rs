//! Tasks and values that a host refers to by id: root tasks, the initialization of
//! packages loaded at run time, and pinned values.
use std::collections::HashMap;

use bex2_abi::{FUTURE_PENDING, OSWorker, RtPanic, TrampolineFn};
use bex2_heap::RootVisitor;
use bex2_heap_types::{FUTURE_CANCELLED, FUTURE_READY, Value};

use crate::{
    future::{future_read_settled, future_status, value_as_future},
    pkg_init::InitEntry,
    scheduler::{BexScheduler, SpawnOptions},
    task::{BexTask, BexTaskRef, BootSlots, RootCall, RootCallEnd, RunItem},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RootTaskId(pub u64);

#[derive(Debug, Clone, Copy)]
pub enum RootTaskOutcome {
    Pending,
    Returned(Value),
    Threw { value: Value, context: Value },
}

/// A root task whose outcome nobody has taken yet.
struct Root {
    /// The task, while it can be cancelled.
    task: Option<BexTaskRef>,
    outcome: RootTaskOutcome,
}

/// What hosts refer to by id. The collector visits every value in it.
#[derive(Default)]
pub(crate) struct HostTable {
    last_id: u64,
    roots: HashMap<u64, Root>,
    pins: HashMap<u64, Vec<Value>>,
}

impl HostTable {
    fn new_id(&mut self) -> u64 {
        self.last_id += 1;
        self.last_id
    }

    /// # Safety
    /// The world must be stopped.
    pub(crate) unsafe fn visit_gc_roots(&mut self, visitor: &mut dyn RootVisitor) {
        let outcomes = self
            .roots
            .values_mut()
            .flat_map(|root| match &mut root.outcome {
                RootTaskOutcome::Pending => [None, None],
                RootTaskOutcome::Returned(value) => [Some(value), None],
                RootTaskOutcome::Threw { value, context } => [Some(value), Some(context)],
            });
        for value in outcomes.flatten().chain(self.pins.values_mut().flatten()) {
            // SAFETY: Forwarded from the caller.
            unsafe { visitor.visit_value(value, false) };
        }
    }
}

/// Stores how a root task ended in the [`HostTable`] of its scheduler.
struct StoreOutcome {
    scheduler: *const BexScheduler,
    id: u64,
    is_static_init: bool,
}

// SAFETY: the scheduler is `Sync`, and it owns the task that owns this.
unsafe impl Send for StoreOutcome {}

impl RootCall for StoreOutcome {
    fn prepare(&mut self, _: &mut OSWorker, _: &mut BootSlots<'_>) -> Option<TrampolineFn> {
        unreachable!("a root task is spawned with its entry point")
    }

    fn complete(self: Box<Self>, worker: &mut OSWorker, end: RootCallEnd) {
        let outcome = match end {
            RootCallEnd::Returned(value) => RootTaskOutcome::Returned(value),
            RootCallEnd::Threw { value, context, .. } => RootTaskOutcome::Threw { value, context },
            RootCallEnd::NotStarted | RootCallEnd::CancelledBeforeStart => {
                let (value, context) = worker
                    .build_panic_with_cause(RtPanic::Cancelled("task cancelled"), Value::NULL);
                RootTaskOutcome::Threw { value, context }
            }
        };
        // SAFETY: the scheduler owns the task that owned this.
        let scheduler = unsafe { &*self.scheduler };
        // Otherwise the thread that waits for this task still has to leave the worker loop
        // before another one may use the scheduler.
        if cfg!(stackless) && self.is_static_init {
            scheduler.pkg_init.complete(match outcome {
                RootTaskOutcome::Threw { value, context } => Err((value, context)),
                _ => Ok(()),
            });
        }
        // An abandoned root is no longer in the table.
        if let Some(root) = scheduler.hosted.lock().roots.get_mut(&self.id) {
            root.task = None;
            root.outcome = outcome;
        }
        scheduler.on_root_ended();
    }
}

/// The `$init` of a package loaded at run time, as a task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PackageInitId {
    /// Of its future.
    pin: u64,
    /// Its handle, or 0 if it was cancelled before it had a task.
    task: u64,
}

pub enum PackageInitOutcome {
    Returned,
    Cancelled,
    Threw { value: Value, context: Value },
}

impl BexScheduler {
    /// Queues a root task, which runs what `install` sets. Its outcome is kept until
    /// [`Self::take_root_outcome`]. Static initialization cannot be cancelled.
    pub(crate) fn spawn_root(
        &self,
        is_static_init: bool,
        install: impl FnOnce(&mut BexTask),
    ) -> RootTaskId {
        let task = self.tasks.allocate();
        // SAFETY: the task is ours until it is queued.
        let (t, task_ref) = unsafe { (&mut *task, BexTaskRef::from_raw(task)) };
        install(t);
        t.is_root = true;
        let id = {
            let mut hosted = self.hosted.lock();
            let id = hosted.new_id();
            let root = Root {
                task: (!is_static_init).then_some(task_ref),
                outcome: RootTaskOutcome::Pending,
            };
            hosted.roots.insert(id, root);
            id
        };
        t.root_call = Some(Box::new(StoreOutcome {
            scheduler: self,
            id,
            is_static_init,
        }));
        self.enqueue_run_item(0, RunItem::from_bex_task(task));
        RootTaskId(id)
    }

    /// The outcome of a root task. It is `Pending` for one that was taken or cancelled.
    pub fn root_outcome(&self, id: RootTaskId) -> RootTaskOutcome {
        let hosted = self.hosted.lock();
        (hosted.roots.get(&id.0)).map_or(RootTaskOutcome::Pending, |root| root.outcome)
    }

    /// Takes the outcome of a root task that has ended.
    pub fn take_root_outcome(&self, id: RootTaskId) -> Option<RootTaskOutcome> {
        let mut hosted = self.hosted.lock();
        if matches!(hosted.roots.get(&id.0)?.outcome, RootTaskOutcome::Pending) {
            return None;
        }
        hosted.roots.remove(&id.0).map(|root| root.outcome)
    }

    /// Runs the `$init` of a package loaded at run time as a child of the running task.
    /// The static-init state is not involved.
    ///
    /// `on_done` is called once, when the task has ended, whether or not it was
    /// cancelled. That can be before this returns. Returns `None`, with an exception on
    /// `worker` and without calling `on_done`, if there is no room for a task.
    ///
    /// # Safety
    /// `init` must be the init function of a registered module, and `worker` must be in
    /// `SAFEPOINT_RUNNING`.
    pub unsafe fn spawn_package_init(
        &self,
        worker: &mut OSWorker,
        init: InitEntry,
        on_done: Box<dyn FnOnce() + Send>,
    ) -> Option<PackageInitId> {
        let mut on_done = Some(on_done);
        let mut task = 0;
        // SAFETY: Forwarded from the caller.
        let future = unsafe {
            self.spawn_child(
                worker,
                Value::NULL,
                SpawnOptions::default(),
                |_, child, _| {
                    init.install(child);
                    child.is_package_init = true;
                    task = child.handle();
                    child.on_done = on_done.take();
                },
            )
        };
        value_as_future(future)?;
        let pin = self.pin_values(vec![future]);
        // The running task was already cancelled, so there is no child.
        if let Some(on_done) = on_done {
            on_done();
        }
        Some(PackageInitId { pin, task })
    }

    /// Takes the outcome of a package init. Returns `None` if it has not ended.
    ///
    /// # Safety
    /// The calling thread's worker must be in `SAFEPOINT_RUNNING` until the values
    /// returned are rooted.
    pub unsafe fn take_init_outcome(&self, id: PackageInitId) -> Option<PackageInitOutcome> {
        let future = value_as_future(*self.hosted.lock().pins.get(&id.pin)?.first()?)?;
        // SAFETY: the future is pinned, and the caller keeps it from moving.
        if unsafe { future_status(future) } == FUTURE_PENDING {
            return None;
        }
        // SAFETY: as above, and it has settled.
        let (status, value, context) = unsafe { future_read_settled(future) };
        let outcome = match status {
            FUTURE_READY => PackageInitOutcome::Returned,
            FUTURE_CANCELLED if value.is_null() => PackageInitOutcome::Cancelled,
            _ => PackageInitOutcome::Threw { value, context },
        };
        self.forget_init(id);
        Some(outcome)
    }

    /// Asks a package init to end. It can still run for a while, for example its `defer`
    /// blocks, before `on_done` is called.
    pub fn cancel_init(&self, id: PackageInitId) {
        self.cancel_task(id.task);
    }

    /// Drops the outcome of a package init.
    pub fn forget_init(&self, id: PackageInitId) {
        self.unpin_values(id.pin);
    }

    /// Keeps `values` alive, and up to date when they move, until
    /// [`Self::unpin_values`].
    pub fn pin_values(&self, values: Vec<Value>) -> u64 {
        let mut hosted = self.hosted.lock();
        let id = hosted.new_id();
        hosted.pins.insert(id, values);
        id
    }

    pub fn unpin_values(&self, id: u64) -> Vec<Value> {
        self.hosted.lock().pins.remove(&id).unwrap_or_default()
    }
}

#[cfg(stackless)]
impl BexScheduler {
    /// Starts `trampoline(args, type_args)` as a root task. It runs when the
    /// driver runs; read its outcome with [`Self::root_outcome`].
    ///
    /// # Safety
    /// `trampoline` must be a valid `TrampolineFn` of a registered program.
    pub unsafe fn spawn_root_task(
        &self,
        trampoline: TrampolineFn,
        args: Vec<Value>,
        type_args: Vec<Value>,
    ) -> RootTaskId {
        self.spawn_root(false, |task| {
            task.boot_args = args;
            task.boot_type_args = type_args;
            task.set_boot(trampoline as usize);
        })
    }

    /// Starts static program initialization as a root task, unless it already
    /// ran. Returns `None` when initialization is already done; if it failed
    /// earlier, the failure is set on `worker` and `None` is returned.
    ///
    /// # Safety
    /// `init` must run the registered program's init function.
    pub unsafe fn spawn_program_init(
        &self,
        worker: &mut OSWorker,
        init: InitEntry,
    ) -> Option<RootTaskId> {
        (self.pkg_init.claim(worker)).then(|| self.spawn_root(true, |task| init.install(task)))
    }

    /// Cancels a root task and everything below it, and drops its outcome. It runs no
    /// more compiled code once it returns to the driver, not even `defer` blocks.
    ///
    /// Does nothing to static initialization.
    pub fn cancel_root_task(&self, id: RootTaskId) {
        let task = {
            let mut hosted = self.hosted.lock();
            match hosted.roots.get(&id.0) {
                // Static initialization, still running.
                Some(Root {
                    task: None,
                    outcome: RootTaskOutcome::Pending,
                }) => return,
                _ => hosted.roots.remove(&id.0).and_then(|root| root.task),
            }
        };
        if let Some(task) = task {
            // SAFETY: slab tasks never move, and this one is still running: it clears
            // `Root::task` when it ends. The stackless model has one thread.
            unsafe {
                (*task.ptr).abandoned = true;
                self.cancel_task_ref(task);
            }
        }
    }

    pub fn pinned_values(&self, id: u64) -> Vec<Value> {
        let hosted = self.hosted.lock();
        hosted.pins.get(&id).cloned().unwrap_or_default()
    }

    pub fn set_pinned_value(&self, id: u64, index: usize, value: Value) {
        let mut hosted = self.hosted.lock();
        if let Some(slot) = (hosted.pins.get_mut(&id)).and_then(|values| values.get_mut(index)) {
            *slot = value;
        }
    }
}
