//! Live task introspection and stuck-task / deadlock reporting for
//! [`BexScheduler`], powering `baml.future._task_report`,
//! `baml.future._task_stack`, and `Future.stack_trace()`.
//!
//! Snapshots every unfinished [`BexTask`] inside a Stop-The-World safepoint
//! (`SafepointCoordinator::with_stop_the_world`), then resolves debug frames,
//! wait edges, and deadlock cycles after resuming all workers.

use std::{
    collections::{HashMap, HashSet},
    ffi::c_void,
    fmt,
    num::NonZeroU64,
    ptr,
    sync::{Arc, atomic::Ordering},
};

#[cfg(not(stackless))]
use bex2_abi::AnchorSegment;
use bex2_abi::{FUTURE_PENDING, OSWorker};

#[cfg(not(stackless))]
use crate::task::SwitchFrame;
use crate::{
    future::{future_status, value_as_future},
    scheduler::BexScheduler,
    task::{ActiveWait, BexTask, BexTaskRef, TASK_PARKED},
};

/// Maximum number of compiled stack frames captured per task.
const MAX_CAPTURE_FRAMES: usize = 64;

/// Maximum number of deadlock cycles named in a single report (matching VM).
const MAX_CYCLES: usize = 16;

/// A task as the report saw it.
#[derive(Clone, Debug)]
pub struct StuckTask {
    /// The task id (`baml.spawn.TaskId`).
    pub id: NonZeroU64,
    /// Where it was spawned (`Plan.name`, or the function it was spawned in);
    /// `None` for a root task called from the host.
    pub origin: Option<Arc<str>>,
    pub waiting: Waiting,
    /// Its BAML stack, outermost first, `<builtin>/` stdlib frames omitted:
    /// `(file, 1-based line, function_name)`.
    pub frames: Vec<(String, i64, String)>,
    /// Identity ID of the pending `FutureObject` it settles, if assigned.
    pub settles: Option<u32>,
}

/// What a task in the report is waiting for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Waiting {
    /// Not parked: it was running, and paused for the report.
    Running,
    /// Spawned, and not started yet: waiting for its `spawn with` semaphores,
    /// if any, to admit it.
    Starting,
    /// `atomic` keys, held by these tasks. Empty when the keys it needs are
    /// free but it is queued behind other waiters.
    Keys(Vec<NonZeroU64>),
    /// A slot of a semaphore, through `acquire` or `with`.
    Slot,
    /// The task that settles the future it awaits; `None` when no task does
    /// (a future from the host, or one already settling).
    Task(Option<NonZeroU64>),
    /// The first of several futures to settle, and the tasks settling them.
    AnyTask(Vec<NonZeroU64>),
    /// Any other runtime/IO wait: sleep, channel, I/O, or GC finalizer wait.
    SysOp(&'static str),
}

/// One link in a deadlock: a task, and how it waits on the next one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitsOn {
    /// For a key the next task holds.
    Key,
    /// For the next task to settle the future it awaits.
    Await,
}

/// What to tell the user when [`BexScheduler::is_deadlocked`].
pub const DEADLOCK_MESSAGE: &str =
    "deadlock: all BAML tasks are blocked with no pending timers or host operations";

/// Every unfinished task, and each deadlock among them.
#[derive(Clone, Debug, Default)]
pub struct TaskReport {
    /// Sorted by task id.
    pub tasks: Vec<StuckTask>,
    /// Each cycle once, starting from its lowest task id: `(task, how it
    /// waits on the next)`, the last link pointing back to the first task.
    pub deadlocks: Vec<Vec<(NonZeroU64, WaitsOn)>>,
}

impl TaskReport {
    /// The task settling `future_id` and every task it waits on, directly or
    /// through others, with the deadlocks among them: what is holding that
    /// one task up. Empty when no task settles `future_id`.
    #[must_use]
    pub fn holding_up(&self, future_id: u32) -> Self {
        let Some(first) = self.task_settling(future_id) else {
            return Self::default();
        };
        let mut keep = HashSet::from([first.id]);
        let mut pending = vec![first];
        while let Some(task) = pending.pop() {
            let waits_on: &[NonZeroU64] = match &task.waiting {
                Waiting::Keys(ids) | Waiting::AnyTask(ids) => ids,
                Waiting::Task(Some(id)) => std::slice::from_ref(id),
                _ => &[],
            };
            for id in waits_on {
                if keep.insert(*id)
                    && let Some(next) = self.tasks.iter().find(|task| task.id == *id)
                {
                    pending.push(next);
                }
            }
        }
        let tasks: Vec<StuckTask> = self
            .tasks
            .iter()
            .filter(|task| keep.contains(&task.id))
            .cloned()
            .collect();
        let deadlocks = find_cycles(&tasks);
        Self { tasks, deadlocks }
    }

    /// The task settling `future_id`, if one is still running.
    pub fn task_settling(&self, future_id: u32) -> Option<&StuckTask> {
        self.tasks
            .iter()
            .find(|task| task.settles == Some(future_id))
    }

    fn from_raw_snapshot(raw: RawSnapshot) -> Self {
        let handle_to_id: HashMap<u64, NonZeroU64> =
            raw.tasks.iter().map(|t| (t.task_handle, t.id)).collect();
        let ref_to_id: HashMap<BexTaskRef, NonZeroU64> =
            raw.tasks.iter().map(|t| (t.task_ref, t.id)).collect();

        let mut blocked_by: Vec<(NonZeroU64, NonZeroU64)> = raw
            .blocked_by
            .into_iter()
            .filter_map(|(waiter, holder)| {
                Some((*ref_to_id.get(&waiter)?, *ref_to_id.get(&holder)?))
            })
            .collect();
        blocked_by.sort_unstable();
        blocked_by.dedup();

        let mut tasks: Vec<StuckTask> = raw
            .tasks
            .into_iter()
            .map(|task| {
                let waiting = match task.wait {
                    RawWait::Running => Waiting::Running,
                    RawWait::Starting => Waiting::Starting,
                    RawWait::SingleFuture(handle) => Waiting::Task(
                        (handle != 0)
                            .then(|| handle_to_id.get(&handle).copied())
                            .flatten(),
                    ),
                    // A wait for the first of one future is a plain await
                    // (`all_settled` collects its inputs one at a time so).
                    RawWait::AwaitAny(handles) => match handles.as_slice() {
                        [handle] => Waiting::Task(
                            (*handle != 0)
                                .then(|| handle_to_id.get(handle).copied())
                                .flatten(),
                        ),
                        handles => Waiting::AnyTask(
                            handles
                                .iter()
                                .filter(|&&h| h != 0)
                                .filter_map(|h| handle_to_id.get(h).copied())
                                .collect(),
                        ),
                    },
                    RawWait::AtomicLock => Waiting::Keys(
                        blocked_by
                            .iter()
                            .filter(|(waiter, _)| *waiter == task.id)
                            .map(|(_, holder)| *holder)
                            .collect(),
                    ),
                    RawWait::SemaphorePermit => Waiting::Slot,
                    RawWait::SysOp(path) => Waiting::SysOp(path),
                };
                let origin = if task.is_root {
                    None
                } else {
                    task.spawn_name
                        .or_else(|| resolve_spawn_origin(task.spawn_pc).map(Arc::from))
                        .or_else(|| Some(Arc::from("<unknown spawn site>")))
                };
                let frames = resolve_raw_frames(&task.raw_frames);
                StuckTask {
                    id: task.id,
                    origin,
                    waiting,
                    frames,
                    settles: task.settles_future_id,
                }
            })
            .collect();
        tasks.sort_by_key(|task| task.id);
        let deadlocks = find_cycles(&tasks);
        Self { tasks, deadlocks }
    }
}

/// Each simple cycle of "waits on", once, from its lowest task id. A key wait
/// or a single await is a link: the task cannot go on until that one task
/// does. A semaphore slot or a wait for the first of several futures is not:
/// any of several tasks could free it.
fn find_cycles(tasks: &[StuckTask]) -> Vec<Vec<(NonZeroU64, WaitsOn)>> {
    let links: HashMap<NonZeroU64, Vec<(NonZeroU64, WaitsOn)>> = tasks
        .iter()
        .map(|task| {
            let next = match &task.waiting {
                Waiting::Keys(holders) => holders.iter().map(|id| (*id, WaitsOn::Key)).collect(),
                Waiting::Task(Some(id)) => vec![(*id, WaitsOn::Await)],
                _ => Vec::new(),
            };
            (task.id, next)
        })
        .collect();
    let mut cycles = Vec::new();
    for task in tasks {
        if cycles.len() >= MAX_CYCLES {
            break;
        }
        cycles_through(task.id, &links, &mut cycles);
    }
    cycles
}

/// Johnson's search: every simple cycle through `start` among tasks with
/// higher ids, so each cycle is found once, from its lowest id.
fn cycles_through(
    start: NonZeroU64,
    links: &HashMap<NonZeroU64, Vec<(NonZeroU64, WaitsOn)>>,
    cycles: &mut Vec<Vec<(NonZeroU64, WaitsOn)>>,
) {
    #[derive(Clone, Copy)]
    struct Frame {
        task: NonZeroU64,
        next_link: usize,
        reached_start: bool,
    }
    let links_of = |task: NonZeroU64| links.get(&task).map_or(&[][..], Vec::as_slice);
    let mut blocked = HashSet::from([start]);
    let mut unblocks: HashMap<NonZeroU64, HashSet<NonZeroU64>> = HashMap::new();
    let mut path: Vec<(NonZeroU64, WaitsOn)> = Vec::new();
    let mut stack = vec![Frame {
        task: start,
        next_link: 0,
        reached_start: false,
    }];
    while let Some(&frame) = stack.last() {
        let top = stack.len() - 1;
        if let Some(&(next, how)) = links_of(frame.task).get(frame.next_link) {
            stack[top].next_link += 1;
            if next == start {
                path.push((frame.task, how));
                cycles.push(path.clone());
                path.pop();
                stack[top].reached_start = true;
                if cycles.len() >= MAX_CYCLES {
                    return;
                }
            } else if next > start && blocked.insert(next) {
                path.push((frame.task, how));
                stack.push(Frame {
                    task: next,
                    next_link: 0,
                    reached_start: false,
                });
            }
            continue;
        }
        stack.pop();
        if frame.reached_start {
            unblock(frame.task, &mut blocked, &mut unblocks);
        } else {
            for &(next, _) in links_of(frame.task) {
                if next > start {
                    unblocks.entry(next).or_default().insert(frame.task);
                }
            }
        }
        if let Some(parent) = stack.last_mut() {
            parent.reached_start |= frame.reached_start;
            path.pop();
        }
    }
}

fn unblock(
    task: NonZeroU64,
    blocked: &mut HashSet<NonZeroU64>,
    unblocks: &mut HashMap<NonZeroU64, HashSet<NonZeroU64>>,
) {
    let mut pending = vec![task];
    while let Some(task) = pending.pop() {
        if blocked.remove(&task) {
            pending.extend(unblocks.remove(&task).into_iter().flatten());
        }
    }
}

/// Nothing for an empty report.
impl fmt::Display for TaskReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = self.tasks.len();
        if count == 0 {
            return Ok(());
        }
        writeln!(
            f,
            "{count} {} still running:",
            if count == 1 { "task" } else { "tasks" }
        )?;
        for task in &self.tasks {
            write!(f, "{task}")?;
        }
        for cycle in &self.deadlocks {
            write!(f, "deadlock: task {}", cycle[0].0)?;
            for (i, (_, how)) in cycle.iter().enumerate() {
                let next = cycle.get(i + 1).map_or(cycle[0].0, |(id, _)| *id);
                let link = match how {
                    WaitsOn::Key => "waits for a key held by",
                    WaitsOn::Await => "awaits",
                };
                if i == 0 {
                    write!(f, " {link} task {next}")?;
                } else {
                    write!(f, ", which {link} task {next}")?;
                }
            }
            writeln!(f)?;
        }
        Ok(())
    }
}

/// `task N (spawned in f), what it waits for`, then its stack, a line per frame.
impl fmt::Display for StuckTask {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "task {}", self.id)?;
        match &self.origin {
            Some(origin) => write!(f, " (spawned in {origin})")?,
            None => write!(f, " (called from the host)")?,
        }
        writeln!(f, ", {}", Describe(&self.waiting))?;
        for (file, line, function_name) in &self.frames {
            writeln!(f, "  File \"{file}\", line {line}, in {function_name}")?;
        }
        Ok(())
    }
}

struct Describe<'a>(&'a Waiting);

impl fmt::Display for Describe<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let tasks = |ids: &[NonZeroU64]| {
            ids.iter()
                .map(|id| format!("task {id}"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        match self.0 {
            Waiting::Running => write!(f, "running"),
            Waiting::Starting => write!(f, "not started yet"),
            Waiting::Keys(holders) if holders.is_empty() => {
                write!(f, "waiting behind other tasks queued for its keys")
            }
            Waiting::Keys(holders) => write!(f, "waiting for a key held by {}", tasks(holders)),
            Waiting::Slot => write!(f, "waiting for a semaphore slot"),
            Waiting::Task(Some(id)) => write!(f, "awaiting task {id}"),
            Waiting::Task(None) => write!(f, "awaiting a future"),
            Waiting::AnyTask(ids) if ids.is_empty() => write!(f, "awaiting futures"),
            Waiting::AnyTask(ids) => write!(f, "awaiting the first of {}", tasks(ids)),
            Waiting::SysOp(path) => write!(f, "in {path}"),
        }
    }
}

// ============================================================================
// STW Raw Snapshot Collection (Zero GC Allocations / Debug-Info Locks Under STW)
// ============================================================================

enum RawWait {
    Running,
    Starting,
    SingleFuture(u64),
    AwaitAny(Vec<u64>),
    AtomicLock,
    SemaphorePermit,
    SysOp(&'static str),
}

#[cfg(not(stackless))]
type RawFrames = Vec<usize>;
#[cfg(stackless)]
type RawFrames = Vec<u32>;

struct RawTaskSnapshot {
    task_ref: BexTaskRef,
    task_handle: u64,
    id: NonZeroU64,
    is_root: bool,
    settles_future_id: Option<u32>,
    spawn_name: Option<Arc<str>>,
    spawn_pc: usize,
    wait: RawWait,
    raw_frames: RawFrames,
}

struct RawSnapshot {
    tasks: Vec<RawTaskSnapshot>,
    blocked_by: Vec<(BexTaskRef, BexTaskRef)>,
}

/// Initiator worker's own stack anchor captured before taking `&mut worker.0`
/// into `with_stop_the_world`, avoiding any raw-pointer aliasing with the
/// exclusive mutator borrow.
struct InitiatorCtx {
    worker_ptr: *const c_void,
    #[cfg(not(stackless))]
    anchor_head: *const AnchorSegment,
    #[cfg(stackless)]
    top_fp: usize,
}

impl InitiatorCtx {
    fn from_worker(worker: &OSWorker) -> Self {
        Self {
            worker_ptr: ptr::from_ref(worker).cast::<c_void>(),
            #[cfg(not(stackless))]
            anchor_head: worker.header.anchor_head.get().cast_const(),
            #[cfg(stackless)]
            top_fp: worker.ext.top_fp.get(),
        }
    }
}

#[cfg(not(stackless))]
unsafe fn collect_task_raw_frames(task: *const BexTask, initiator: &InitiatorCtx) -> RawFrames {
    let mut pcs = Vec::new();
    // SAFETY: STW holds exclusive world; `task` is a live non-moving `BexTask`.
    let t = unsafe { &*task };
    if !t.has_started {
        return pcs;
    }
    if t.has_switch_frame {
        let sp = t.sp;
        if sp == 0 {
            return pcs;
        }
        // SAFETY: Suspended task has a valid `SwitchFrame` at `sp`.
        let frame = unsafe { &*(sp as *const SwitchFrame) };
        let top_seg = t.saved_anchor_head.cast_const();
        let top_stop_fp = if !top_seg.is_null() {
            unsafe { (*top_seg).stop_fp.get() }
        } else {
            t.boot_fp
        };
        unsafe {
            bex2_abi::collect_compiled_segment_pcs(
                frame.ret_pc,
                frame.saved_fp,
                top_stop_fp,
                MAX_CAPTURE_FRAMES,
                &mut pcs,
            );
        }
        if !top_seg.is_null() {
            let prev = unsafe { (*top_seg).prev.get().cast_const() };
            if !prev.is_null() && pcs.len() < MAX_CAPTURE_FRAMES {
                let rest = unsafe {
                    bex2_abi::collect_compiled_return_pcs(prev, MAX_CAPTURE_FRAMES - pcs.len())
                };
                pcs.extend(rest);
            }
        }
    } else if !t.current_worker.is_null() {
        let anchor_head = if ptr::eq(t.current_worker.cast_const(), initiator.worker_ptr) {
            initiator.anchor_head
        } else {
            let peer = t.current_worker.cast::<OSWorker>();
            // SAFETY: Peer `OSWorker` is paused at a STW safepoint.
            unsafe { (&*peer).header.anchor_head.get().cast_const() }
        };
        if !anchor_head.is_null() {
            pcs = unsafe { bex2_abi::collect_compiled_return_pcs(anchor_head, MAX_CAPTURE_FRAMES) };
        }
    }
    pcs
}

#[cfg(stackless)]
unsafe fn collect_task_raw_frames(task: *const BexTask, initiator: &InitiatorCtx) -> RawFrames {
    // SAFETY: STW holds exclusive world; `task` is a live non-moving `BexTask`.
    let t = unsafe { &*task };
    if !t.has_started {
        return Vec::new();
    }
    if t.has_switch_frame {
        let sp = t.sp;
        if sp != 0 && sp < t.boot_fp {
            // SAFETY: Suspended stackless task has valid frame chain `sp..boot_fp`.
            return unsafe { bex2_heap::collect_frame_site_ids(sp, t.boot_fp, MAX_CAPTURE_FRAMES) };
        }
    } else if !t.current_worker.is_null() {
        let top_fp = if ptr::eq(t.current_worker.cast_const(), initiator.worker_ptr) {
            initiator.top_fp
        } else {
            let peer = t.current_worker.cast::<OSWorker>();
            // SAFETY: Peer `OSWorker` is paused at STW.
            unsafe { (&*peer).ext.top_fp.get() }
        };
        if top_fp != 0 && top_fp < t.boot_fp {
            // SAFETY: Active stackless task has valid frame chain `top_fp..boot_fp`.
            return unsafe {
                bex2_heap::collect_frame_site_ids(top_fp, t.boot_fp, MAX_CAPTURE_FRAMES)
            };
        }
    }
    Vec::new()
}

#[cfg(not(stackless))]
fn resolve_raw_frames(raw: &RawFrames) -> Vec<(String, i64, String)> {
    bex2_abi::resolve_native_return_pcs(raw, false)
}

#[cfg(stackless)]
fn resolve_raw_frames(raw: &RawFrames) -> Vec<(String, i64, String)> {
    bex2_abi::resolve_wasm_site_ids(raw, true)
}

#[cfg(not(stackless))]
fn resolve_spawn_origin(spawn_pc: usize) -> Option<String> {
    bex2_abi::resolve_native_pc_function_name(spawn_pc)
}

#[cfg(stackless)]
fn resolve_spawn_origin(spawn_pc: usize) -> Option<String> {
    u32::try_from(spawn_pc)
        .ok()
        .and_then(bex2_abi::resolve_wasm_site_function_name)
}

/// Returns the non-zero identity ID of `task.future` iff `task.future` is still
/// pending and attached to `task_handle`.
unsafe fn pending_future_identity_id(task: &BexTask, task_handle: u64) -> Option<u32> {
    let fut = value_as_future(task.future)?;
    let fut_task_handle = unsafe { (*fut).task.load(Ordering::Acquire) };
    if fut_task_handle != task_handle || unsafe { future_status(fut) } != FUTURE_PENDING {
        return None;
    }
    let id = unsafe { (*fut).identity_id.load(Ordering::Acquire) };
    (id != 0).then_some(id)
}

unsafe fn extract_raw_wait(task: &BexTask) -> RawWait {
    if !task.has_started {
        return RawWait::Starting;
    }
    match &task.active_wait {
        ActiveWait::None => RawWait::Running,
        ActiveWait::SpawnSemaphores { .. } => RawWait::Starting,
        ActiveWait::SingleFuture { .. } => {
            let target_handle = value_as_future(task.park_val0)
                .map_or(0, |f| unsafe { (*f).task.load(Ordering::Acquire) });
            RawWait::SingleFuture(target_handle)
        }
        ActiveWait::AwaitAny {
            awaited_handles, ..
        } => {
            let mut seen = HashSet::with_capacity(awaited_handles.len());
            let mut handles = Vec::with_capacity(awaited_handles.len());
            for &handle in awaited_handles {
                if seen.insert(handle) {
                    handles.push(handle);
                }
            }
            RawWait::AwaitAny(handles)
        }
        ActiveWait::AtomicLock { .. } => RawWait::AtomicLock,
        ActiveWait::SemaphorePermit { .. } => RawWait::SemaphorePermit,
        ActiveWait::Sleep { .. } => RawWait::SysOp("baml.sys._sleep"),
        ActiveWait::ChannelWait { is_send, .. } => RawWait::SysOp(if *is_send {
            "baml.sync.Channel.send"
        } else {
            "baml.sync.Channel.recv"
        }),
        ActiveWait::IoWait { .. } | ActiveWait::AsyncOp { .. } | ActiveWait::NetWait { .. } => {
            RawWait::SysOp("baml.io")
        }
        ActiveWait::FinalizerEpoch { .. } => RawWait::SysOp("baml.sys.collect_garbage"),
        ActiveWait::FinalizerQueue => RawWait::SysOp("baml.sys.finalizer"),
    }
}

/// Whether only another task can end `task`'s wait: not a timer, the host, I/O or
/// a collection. `live` holds the handles of all unfinished tasks; a future that
/// none of them settles is one the host or a finishing task settles.
///
/// # Safety
/// The world is stopped.
unsafe fn waits_for_tasks_only(task: &BexTask, live: &HashSet<u64>) -> bool {
    match &task.active_wait {
        ActiveWait::SingleFuture { .. } => value_as_future(task.park_val0).is_some_and(|f| {
            // SAFETY: the parked task keeps the future it awaits alive.
            live.contains(&unsafe { (*f).task.load(Ordering::Acquire) })
        }),
        ActiveWait::AwaitAny {
            awaited_handles, ..
        } => awaited_handles.iter().all(|handle| live.contains(handle)),
        ActiveWait::AtomicLock { .. }
        | ActiveWait::SemaphorePermit { .. }
        | ActiveWait::SpawnSemaphores { .. } => true,
        ActiveWait::ChannelWait { deadline_ns, .. } => matches!(*deadline_ns, 0 | u64::MAX),
        // The finalizer task, with nothing to clean up, and a task that waits for it.
        ActiveWait::FinalizerQueue | ActiveWait::FinalizerEpoch { .. } => true,
        ActiveWait::None
        | ActiveWait::Sleep { .. }
        | ActiveWait::IoWait { .. }
        | ActiveWait::AsyncOp { .. }
        | ActiveWait::NetWait { .. } => false,
    }
}

impl BexScheduler {
    /// Whether the program can never go on: its main task (or another root task)
    /// has not finished, every task waits for another one, and nothing outside
    /// BAML could end a wait.
    ///
    /// Only BAML code running in a task can end such a wait, so it is enough that
    /// no task runs or can be woken. Timers, I/O, blocking calls and host
    /// callbacks wake tasks whose wait says so, or run as native futures; either
    /// makes this `false`. The embedder must know that it will not start another
    /// task itself, such as a call into the program.
    pub fn is_deadlocked(&self, worker: &mut OSWorker) -> bool {
        // A permit nothing refers to any more goes back when it is collected, and a
        // finalizer may wake a task. Tasks that are stuck again after that may have
        // left new garbage, so only a collection that frees nothing settles it.
        while self.all_tasks_stuck(worker) {
            let report = worker.collect_major(0);
            let freed = report.stats.freed_droppable_count + report.stats.revived_cleanup_count;
            if report.ran_collection && freed == 0 {
                return true;
            }
        }
        false
    }

    pub(crate) fn all_tasks_stuck(&self, worker: &mut OSWorker) -> bool {
        let safepoint = Arc::clone(&worker.runtime().safepoint);
        safepoint
            .with_peers_idle(&mut worker.0, |_stw| {
                // SAFETY: the world is stopped and the peers are idle.
                unsafe { self.all_tasks_stuck_under_stw() }
            })
            .unwrap_or(false)
    }

    /// # Safety
    /// The world is stopped and no other worker runs anything.
    unsafe fn all_tasks_stuck_under_stw(&self) -> bool {
        if self.has_pending_work() {
            return false;
        }
        let mut live = HashSet::new();
        // SAFETY: forwarded from the caller.
        unsafe {
            self.tasks.for_each_live_task(|task| {
                live.insert((*task).handle());
            });
        }
        let mut stuck = true;
        let mut root_waits = false;
        // SAFETY: forwarded from the caller.
        unsafe {
            self.tasks.for_each_live_task(|task| {
                let t = &*task;
                stuck &=
                    t.state(Ordering::Acquire) == TASK_PARKED && waits_for_tasks_only(t, &live);
                root_waits |= t.is_root;
            });
        }
        stuck && root_waits
    }

    unsafe fn snapshot_tasks_under_stw(&self, initiator: &InitiatorCtx) -> RawSnapshot {
        let mut tasks = Vec::new();
        // SAFETY: Called under Stop-The-World with all mutators paused.
        unsafe {
            self.tasks.for_each_live_task(|task| {
                let t = &*task;
                if t.is_finalizer {
                    return;
                }
                let task_gen = t.generation(Ordering::Acquire);
                let task_handle = t.handle();
                let raw_id = self.current_task_id(task);
                let id = NonZeroU64::new(raw_id).unwrap_or(NonZeroU64::MIN);
                let settles_future_id = pending_future_identity_id(t, task_handle);
                let wait = extract_raw_wait(t);
                let raw_frames = collect_task_raw_frames(task, initiator);
                tasks.push(RawTaskSnapshot {
                    task_ref: BexTaskRef::new(task, task_gen),
                    task_handle,
                    id,
                    is_root: t.is_root,
                    settles_future_id,
                    spawn_name: t.spawn_name.clone(),
                    spawn_pc: t.spawn_pc,
                    wait,
                    raw_frames,
                });
            });
        }
        let blocked_by = self.atomic_locks.blocked_by();
        RawSnapshot { tasks, blocked_by }
    }

    fn capture_stw_snapshot(&self, worker: &mut OSWorker) -> RawSnapshot {
        let safepoint = Arc::clone(&worker.runtime().safepoint);
        loop {
            let initiator = InitiatorCtx::from_worker(worker);
            if let Some(snap) = safepoint.with_stop_the_world(&mut worker.0, |_stw| {
                // SAFETY: All mutators are paused/pinned under STW.
                unsafe { self.snapshot_tasks_under_stw(&initiator) }
            }) {
                return snap;
            }
        }
    }

    /// Every unfinished task.
    #[cfg(not(stackless))]
    pub(crate) fn task_report(&self, worker: &mut OSWorker) -> TaskReport {
        TaskReport::from_raw_snapshot(self.capture_stw_snapshot(worker))
    }

    /// Answers `baml.future._task_report(future_id)`: formats the transitive
    /// wait graph and deadlocks holding up the task settling `future_id`, or
    /// `""` if no live task settles it.
    pub fn task_report_for_future(&self, worker: &mut OSWorker, future_id: i64) -> String {
        let Some(target_id) = u32::try_from(future_id).ok().filter(|&id| id != 0) else {
            return String::new();
        };
        let raw = self.capture_stw_snapshot(worker);
        if !raw
            .tasks
            .iter()
            .any(|t| t.settles_future_id == Some(target_id))
        {
            return String::new();
        }
        let report = TaskReport::from_raw_snapshot(raw);
        report.holding_up(target_id).to_string()
    }

    /// Answers `baml.future._task_stack(future_id)`: captures the outermost-first
    /// user stack frames `(file, line, function_name)` of the live task settling
    /// `future_id`, or `None` if settled / not found.
    pub fn task_stack_for_future(
        &self,
        worker: &mut OSWorker,
        future_id: i64,
    ) -> Option<Vec<(String, i64, String)>> {
        let target_id = u32::try_from(future_id).ok().filter(|&id| id != 0)?;
        let safepoint = Arc::clone(&worker.runtime().safepoint);
        let raw_frames = loop {
            let initiator = InitiatorCtx::from_worker(worker);
            if let Some(found) = safepoint.with_stop_the_world(&mut worker.0, |_stw| {
                let mut found: Option<RawFrames> = None;
                // SAFETY: All mutators are paused/pinned under STW.
                unsafe {
                    self.tasks.for_each_live_task(|task| {
                        if found.is_some() {
                            return;
                        }
                        let t = &*task;
                        if t.is_finalizer {
                            return;
                        }
                        let task_handle = t.handle();
                        if pending_future_identity_id(t, task_handle) == Some(target_id) {
                            found = Some(collect_task_raw_frames(task, &initiator));
                        }
                    });
                }
                found
            }) {
                break found;
            }
        };
        raw_frames.map(|raw| resolve_raw_frames(&raw))
    }
}
