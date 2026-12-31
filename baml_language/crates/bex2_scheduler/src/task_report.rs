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
use bex2_abi::OSWorker;

#[cfg(not(stackless))]
use crate::task::suspended_segments;
use crate::{
    future::{WaiterNode, value_as_future},
    scheduler::BexScheduler,
    task::{
        ActiveWait, BexTask, BexTaskRef, BexTaskSlab, TASK_DEAD, TASK_PARKED, pack_task_handle,
    },
};

const MAX_CAPTURE_FRAMES: usize = 64;

const MAX_CYCLES: usize = 16;

#[derive(Clone, Debug)]
pub struct StuckTask {
    pub id: NonZeroU64,
    pub origin: Option<Arc<str>>,
    pub waiting: Waiting,
    /// Its BAML stack, outermost first, `<builtin>/` stdlib frames omitted:
    /// `(file, 1-based line, function_name)`.
    pub frames: Vec<(String, i64, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Waiting {
    Running,
    Starting,
    /// `atomic` keys, held by these tasks. Empty when the keys it needs are
    /// free but it is queued behind other waiters.
    Keys(Vec<NonZeroU64>),
    Slot,
    /// The task that settles the future it awaits; `None` when no task does
    /// (a future from the host, or one already settling).
    Task(Option<NonZeroU64>),
    AnyTask(Vec<NonZeroU64>),
    SysOp(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitsOn {
    Key,
    Await,
}

/// What to tell the user when [`BexScheduler::is_deadlocked`].
pub const DEADLOCK_MESSAGE: &str =
    "deadlock: all BAML tasks are blocked with no pending timers or host operations";

/// Some tasks and every task they wait on, directly or through others, with the
/// deadlocks among them: what is holding those tasks up.
#[derive(Clone, Debug, Default)]
pub struct TaskReport {
    pub tasks: Vec<StuckTask>,
    /// Each cycle once, starting from its lowest task id: `(task, how it
    /// waits on the next)`, the last link pointing back to the first task.
    pub deadlocks: Vec<Vec<(NonZeroU64, WaitsOn)>>,
}

impl TaskReport {
    /// Empty when no task settles `future_id`.
    fn holding_up(raw: RawSnapshot, future_id: u32) -> Self {
        Self::new(raw, |task| task.settles_future_id == Some(future_id))
    }

    /// Reports the tasks for which `is_first` holds and those they wait on.
    fn new(mut raw: RawSnapshot, is_first: impl Fn(&RawTaskSnapshot) -> bool) -> Self {
        let by_handle: HashMap<u64, usize> = (raw.tasks.iter().enumerate())
            .map(|(i, task)| (task.handle, i))
            .collect();
        for (waiter, holder) in &raw.blocked_by {
            if let Some(&i) = by_handle.get(waiter)
                && let RawWait::Keys(holders) = &mut raw.tasks[i].wait
            {
                holders.push(*holder);
            }
        }

        let ids = |handles: &[u64]| -> Vec<NonZeroU64> {
            let task = |handle| by_handle.get(handle).map(|&i| raw.tasks[i].id);
            handles.iter().filter_map(task).collect()
        };
        let mut pending: Vec<usize> = (0..raw.tasks.len())
            .filter(|&i| is_first(&raw.tasks[i]))
            .collect();
        let mut kept: HashSet<usize> = pending.iter().copied().collect();
        let mut tasks = Vec::new();
        while let Some(i) = pending.pop() {
            let task = &raw.tasks[i];
            let waiting = match &task.wait {
                RawWait::Running => Waiting::Running,
                RawWait::Starting => Waiting::Starting,
                RawWait::Slot => Waiting::Slot,
                RawWait::SysOp(path) => Waiting::SysOp(path),
                RawWait::Keys(holders) => {
                    let mut holders = ids(holders);
                    holders.sort_unstable();
                    holders.dedup();
                    Waiting::Keys(holders)
                }
                // A wait for the first of one future is a plain await
                // (`all_settled` collects its inputs one at a time so).
                RawWait::Futures(handles) if handles.len() == 1 => {
                    Waiting::Task(ids(handles).pop())
                }
                RawWait::Futures(handles) => Waiting::AnyTask(ids(handles)),
            };
            if let RawWait::Keys(handles) | RawWait::Futures(handles) = &task.wait {
                let next = handles.iter().filter_map(|handle| by_handle.get(handle));
                pending.extend(next.filter(|&&i| kept.insert(i)));
            }
            let origin = (!task.is_root).then(|| {
                (task.spawn_name.clone())
                    .or_else(|| resolve_spawn_origin(task.spawn_pc).map(Arc::from))
                    .unwrap_or_else(|| Arc::from("<unknown spawn site>"))
            });
            tasks.push(StuckTask {
                id: task.id,
                origin,
                waiting,
                frames: resolve_raw_frames(&task.raw_frames),
            });
        }
        tasks.sort_by_key(|task| task.id);
        let deadlocks = WaitGraph::new(&tasks).cycles();
        Self { tasks, deadlocks }
    }
}

/// Which tasks wait on which, by index into the report's tasks.
///
/// A key wait or a single await is a link: the task cannot go on until that one
/// task does. A semaphore slot or a wait for the first of several futures is not:
/// any of several tasks could free it.
struct WaitGraph {
    ids: Vec<NonZeroU64>,
    links: Vec<Vec<(usize, WaitsOn)>>,
    waiters: Vec<Vec<usize>>,
    /// How many links of each task lead to, and come from, tasks not in `gone`.
    links_left: Vec<usize>,
    waiters_left: Vec<usize>,
    /// Tasks that are on no cycle, or on none that is still to be found.
    gone: Vec<bool>,
}

impl WaitGraph {
    fn new(tasks: &[StuckTask]) -> Self {
        let index: HashMap<NonZeroU64, usize> = (tasks.iter().enumerate())
            .map(|(i, task)| (task.id, i))
            .collect();
        let mut waiters = vec![Vec::new(); tasks.len()];
        let mut links = Vec::with_capacity(tasks.len());
        for (i, task) in tasks.iter().enumerate() {
            let (next, how): (&[NonZeroU64], _) = match &task.waiting {
                Waiting::Keys(holders) => (holders, WaitsOn::Key),
                Waiting::Task(Some(id)) => (std::slice::from_ref(id), WaitsOn::Await),
                _ => (&[], WaitsOn::Await),
            };
            let next: Vec<(usize, WaitsOn)> = (next.iter())
                .filter_map(|id| Some((*index.get(id)?, how)))
                .collect();
            for &(next, _) in &next {
                waiters[next].push(i);
            }
            links.push(next);
        }
        let mut graph = Self {
            ids: tasks.iter().map(|task| task.id).collect(),
            links_left: links.iter().map(Vec::len).collect(),
            waiters_left: waiters.iter().map(Vec::len).collect(),
            gone: vec![false; tasks.len()],
            links,
            waiters,
        };
        let is_end = |&i: &usize| graph.links_left[i] == 0 || graph.waiters_left[i] == 0;
        let ends = (0..tasks.len()).filter(is_end).collect();
        graph.remove(ends);
        graph
    }

    /// Removes `ends`, and then every task that is left with no link or no
    /// waiter, since a cycle needs both. This follows each link at most twice
    /// over the life of the graph, however long the chains are.
    fn remove(&mut self, mut ends: Vec<usize>) {
        while let Some(i) = ends.pop() {
            if std::mem::replace(&mut self.gone[i], true) {
                continue;
            }
            for &waiter in &self.waiters[i] {
                self.links_left[waiter] -= 1;
                if self.links_left[waiter] == 0 {
                    ends.push(waiter);
                }
            }
            for &(next, _) in &self.links[i] {
                self.waiters_left[next] -= 1;
                if self.waiters_left[next] == 0 {
                    ends.push(next);
                }
            }
        }
    }

    /// Up to [`MAX_CYCLES`] simple cycles, each once, from its lowest task id.
    fn cycles(mut self) -> Vec<Vec<(NonZeroU64, WaitsOn)>> {
        let mut cycles = Vec::new();
        for start in 0..self.ids.len() {
            if cycles.len() >= MAX_CYCLES {
                break;
            }
            if !self.gone[start] {
                self.cycles_through(start, &mut cycles);
                self.remove(vec![start]);
            }
        }
        cycles
    }

    /// Johnson's search: every simple cycle through `start` among the tasks that
    /// are left. Those with lower ids are gone, so each cycle is found once, from
    /// its lowest id.
    fn cycles_through(&self, start: usize, cycles: &mut Vec<Vec<(NonZeroU64, WaitsOn)>>) {
        #[derive(Clone, Copy)]
        struct Frame {
            task: usize,
            next_link: usize,
            reached_start: bool,
        }
        let frame = |task| Frame {
            task,
            next_link: 0,
            reached_start: false,
        };
        let mut blocked = HashSet::from([start]);
        let mut unblocks: HashMap<usize, HashSet<usize>> = HashMap::new();
        let mut path: Vec<(NonZeroU64, WaitsOn)> = Vec::new();
        let mut stack = vec![frame(start)];
        while let Some(top) = stack.last_mut() {
            let task = top.task;
            if let Some(&(next, how)) = self.links[task].get(top.next_link) {
                top.next_link += 1;
                if next == start {
                    top.reached_start = true;
                    path.push((self.ids[task], how));
                    cycles.push(path.clone());
                    path.pop();
                    if cycles.len() >= MAX_CYCLES {
                        return;
                    }
                } else if !self.gone[next] && blocked.insert(next) {
                    path.push((self.ids[task], how));
                    stack.push(frame(next));
                }
                continue;
            }
            let reached_start = top.reached_start;
            stack.pop();
            if reached_start {
                unblock(task, &mut blocked, &mut unblocks);
            } else {
                for &(next, _) in &self.links[task] {
                    unblocks.entry(next).or_default().insert(task);
                }
            }
            if let Some(parent) = stack.last_mut() {
                parent.reached_start |= reached_start;
                path.pop();
            }
        }
    }
}

fn unblock(
    task: usize,
    blocked: &mut HashSet<usize>,
    unblocks: &mut HashMap<usize, HashSet<usize>>,
) {
    let mut pending = vec![task];
    while let Some(task) = pending.pop() {
        if blocked.remove(&task) {
            pending.extend(unblocks.remove(&task).into_iter().flatten());
        }
    }
}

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

/// Tasks are named by their [`BexTask::handle`].
enum RawWait {
    Running,
    Starting,
    /// The settlers of the awaited futures, each once; `0` for one with no settler.
    Futures(Vec<u64>),
    /// The holders of the keys, filled in from [`RawSnapshot::blocked_by`].
    Keys(Vec<u64>),
    Slot,
    SysOp(&'static str),
}

#[cfg(not(stackless))]
type RawFrames = Vec<usize>;
#[cfg(stackless)]
type RawFrames = Vec<u32>;

struct RawTaskSnapshot {
    handle: u64,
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
    /// `(waiter, holder)` for every key wait.
    blocked_by: Vec<(u64, u64)>,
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
        // SAFETY: The task is suspended, and stays so under STW.
        for segment in unsafe { suspended_segments(task) } {
            let (pc, fp, stop_fp) = (segment.pc, segment.fp, segment.stop_fp);
            // SAFETY: As above.
            unsafe {
                bex2_abi::collect_compiled_segment_pcs(
                    pc,
                    fp,
                    stop_fp,
                    MAX_CAPTURE_FRAMES,
                    &mut pcs,
                );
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

unsafe fn pending_future_identity_id(task: &BexTask, task_handle: u64) -> Option<u32> {
    let fut = value_as_future(task.future)?;
    // A settled future has no task.
    if unsafe { (*fut).task.load(Ordering::Acquire) } != task_handle {
        return None;
    }
    let id = unsafe { (*fut).identity_id.load(Ordering::Acquire) };
    (id != 0).then_some(id)
}

/// The handles of the tasks that settle the futures of `nodes`; `0` for one with
/// no such task.
///
/// # Safety
/// `nodes` belong to a parked task, and the world is stopped.
unsafe fn settlers(nodes: &[WaiterNode]) -> impl Iterator<Item = u64> {
    nodes.iter().map(|node| {
        // SAFETY: The nodes of a parked task hold live futures.
        value_as_future(node.future).map_or(0, |f| unsafe { (*f).task.load(Ordering::Acquire) })
    })
}

/// The wait of a task for the futures of `nodes`.
unsafe fn awaited(nodes: &[WaiterNode]) -> RawWait {
    let mut seen = HashSet::with_capacity(nodes.len());
    let handles = unsafe { settlers(nodes) }.filter(|&h| seen.insert(h));
    RawWait::Futures(handles.collect())
}

unsafe fn extract_raw_wait(task: &BexTask) -> RawWait {
    if !task.has_started {
        return RawWait::Starting;
    }
    match &task.active_wait {
        ActiveWait::None => RawWait::Running,
        ActiveWait::SingleFuture { .. } => unsafe {
            awaited(std::slice::from_ref(&task.await_node))
        },
        ActiveWait::AwaitAny { nodes, .. } => unsafe { awaited(nodes) },
        ActiveWait::Admission { ticket, .. } if ticket.is_for_keys() => RawWait::Keys(Vec::new()),
        ActiveWait::Admission { .. } => RawWait::Slot,
        ActiveWait::Sleep { .. } => RawWait::SysOp("baml.sys._sleep"),
        ActiveWait::Channel { .. } => {
            // SAFETY: the task is parked, and the world is stopped.
            let request = unsafe { task.channel_waiter.request() };
            RawWait::SysOp(if request.is_some_and(|request| request.is_send) {
                "baml.sync.Channel.send"
            } else {
                "baml.sync.Channel.recv"
            })
        }
        ActiveWait::AsyncOp { .. } => RawWait::SysOp("baml.io"),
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
    let nodes = match &task.active_wait {
        ActiveWait::SingleFuture { .. } => std::slice::from_ref(&task.await_node),
        ActiveWait::AwaitAny { nodes, .. } => nodes,
        ActiveWait::Admission { .. } => return true,
        ActiveWait::Channel { timer } => return timer.is_none(),
        // The finalizer task, with nothing to clean up, and a task that waits for it.
        ActiveWait::FinalizerQueue | ActiveWait::FinalizerEpoch { .. } => return true,
        ActiveWait::None | ActiveWait::Sleep { .. } | ActiveWait::AsyncOp { .. } => return false,
    };
    // SAFETY: the task is parked.
    unsafe { settlers(nodes) }.all(|handle| live.contains(&handle))
}

/// The unfinished tasks, finalizers included, with their handles.
///
/// # Safety
/// Must only be used under Stop-The-World.
unsafe fn unfinished_tasks(slab: &BexTaskSlab) -> impl Iterator<Item = (&BexTask, u64)> {
    slab.used_slots()
        // SAFETY: Slab slots are valid, and nothing changes them under STW.
        .map(|task| unsafe { &*task })
        .filter(|t| t.state(Ordering::Relaxed) != TASK_DEAD)
        .map(|t| (t, t.handle()))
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
        // SAFETY: forwarded from the caller.
        let tasks = || unsafe { unfinished_tasks(&self.tasks) };
        let live: HashSet<u64> = tasks().map(|(_, handle)| handle).collect();
        let is_stuck = |t: &BexTask| {
            // SAFETY: as above.
            t.state(Ordering::Acquire) == TASK_PARKED && unsafe { waits_for_tasks_only(t, &live) }
        };
        tasks().any(|(t, _)| t.is_root) && tasks().all(|(t, _)| is_stuck(t))
    }

    unsafe fn snapshot_tasks_under_stw(&self, initiator: &InitiatorCtx) -> RawSnapshot {
        // SAFETY: Called under Stop-The-World with all mutators paused.
        let tasks = unsafe { unfinished_tasks(&self.tasks) }
            .filter(|(t, _)| !t.is_finalizer)
            .map(|(t, handle)| {
                let task = ptr::from_ref(t);
                // SAFETY: As above.
                unsafe {
                    let id = self.current_task_id(task.cast_mut());
                    RawTaskSnapshot {
                        handle,
                        id: NonZeroU64::new(id).unwrap_or(NonZeroU64::MIN),
                        is_root: t.is_root,
                        settles_future_id: pending_future_identity_id(t, handle),
                        spawn_name: t.spawn_name.clone(),
                        spawn_pc: t.spawn_pc,
                        wait: extract_raw_wait(t),
                        raw_frames: collect_task_raw_frames(task, initiator),
                    }
                }
            })
            .collect();
        // SAFETY: A slab slot is valid even if the task it was named for is gone.
        let handle =
            |task: BexTaskRef| pack_task_handle(unsafe { (*task.ptr).slab_index }, task.generation);
        let blocked_by = (self.admissions.blocked_by().into_iter())
            .map(|(waiter, holder)| (handle(waiter), handle(holder)))
            .collect();
        RawSnapshot { tasks, blocked_by }
    }

    /// Runs `read` with every other worker stopped.
    fn with_world_stopped<R>(worker: &mut OSWorker, mut read: impl FnMut(&InitiatorCtx) -> R) -> R {
        let safepoint = Arc::clone(&worker.runtime().safepoint);
        loop {
            let initiator = InitiatorCtx::from_worker(worker);
            let result = safepoint.with_stop_the_world(&mut worker.0, |_stw| read(&initiator));
            if let Some(result) = result {
                return result;
            }
        }
    }

    fn snapshot_tasks(&self, worker: &mut OSWorker) -> RawSnapshot {
        Self::with_world_stopped(worker, |initiator| {
            // SAFETY: All mutators are paused/pinned under STW.
            unsafe { self.snapshot_tasks_under_stw(initiator) }
        })
    }

    /// Every unfinished task.
    #[cfg(not(stackless))]
    pub(crate) fn task_report(&self, worker: &mut OSWorker) -> TaskReport {
        TaskReport::new(self.snapshot_tasks(worker), |_| true)
    }

    pub fn task_report_for_future(&self, worker: &mut OSWorker, future_id: i64) -> String {
        let Some(target_id) = u32::try_from(future_id).ok().filter(|&id| id != 0) else {
            return String::new();
        };
        TaskReport::holding_up(self.snapshot_tasks(worker), target_id).to_string()
    }

    pub fn task_stack_for_future(
        &self,
        worker: &mut OSWorker,
        future_id: i64,
    ) -> Option<Vec<(String, i64, String)>> {
        let target_id = u32::try_from(future_id).ok().filter(|&id| id != 0)?;
        // SAFETY: All mutators are paused/pinned under STW.
        let raw = Self::with_world_stopped(worker, |initiator| unsafe {
            let (task, _) = unfinished_tasks(&self.tasks)
                .find(|&(t, handle)| pending_future_identity_id(t, handle) == Some(target_id))?;
            Some(collect_task_raw_frames(task, initiator))
        })?;
        Some(resolve_raw_frames(&raw))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: usize) -> NonZeroU64 {
        NonZeroU64::new(n as u64).unwrap()
    }

    fn task(n: usize, waiting: Waiting) -> StuckTask {
        StuckTask {
            id: id(n),
            origin: None,
            waiting,
            frames: Vec::new(),
        }
    }

    /// Tasks `1..=len`, each awaiting the next, and the last one awaiting `last`.
    fn chain(len: usize, last: Option<usize>) -> Vec<StuckTask> {
        (1..=len)
            .map(|n| {
                let next = if n < len { Some(n + 1) } else { last };
                task(n, Waiting::Task(next.map(id)))
            })
            .collect()
    }

    fn cycle_ids(tasks: &[StuckTask]) -> Vec<Vec<u64>> {
        WaitGraph::new(tasks)
            .cycles()
            .iter()
            .map(|cycle| cycle.iter().map(|(id, _)| id.get()).collect())
            .collect()
    }

    /// The search for cycles starts only from tasks that can be on one, so its
    /// cost does not grow with the square of the length of a chain.
    #[test]
    fn chains_are_not_searched_for_cycles() {
        const LEN: usize = 16_000;
        let left = |graph: &WaitGraph| graph.gone.iter().filter(|&&gone| !gone).count();

        assert_eq!(left(&WaitGraph::new(&chain(LEN, None))), 0);

        // A chain that ends in a deadlock of its last ten tasks.
        let mut graph = WaitGraph::new(&chain(LEN, Some(LEN - 9)));
        assert_eq!(left(&graph), 10);
        // Once searched from its first task, a cycle is not searched again.
        graph.remove(vec![LEN - 10]);
        assert_eq!(left(&graph), 0);
    }

    #[test]
    fn each_cycle_is_named_once_from_its_lowest_task() {
        assert_eq!(cycle_ids(&chain(3, None)), Vec::<Vec<u64>>::new());
        assert_eq!(cycle_ids(&chain(4, Some(2))), [[2, 3, 4]]);
        assert_eq!(cycle_ids(&chain(1, Some(1))), [[1]]);
        // 1 and 3 each wait for keys that both others hold; 4 only waits on them.
        let keys = |holders: &[usize]| Waiting::Keys(holders.iter().map(|&n| id(n)).collect());
        let tasks = [
            task(1, keys(&[2, 3])),
            task(2, Waiting::Task(Some(id(1)))),
            task(3, keys(&[1, 2])),
            task(4, keys(&[1, 3])),
        ];
        assert_eq!(cycle_ids(&tasks), [vec![1, 2], vec![1, 3], vec![1, 3, 2]]);
        // Any of several tasks can end these waits.
        let tasks = [
            task(1, Waiting::AnyTask(vec![id(2), id(3)])),
            task(2, Waiting::Task(Some(id(1)))),
            task(3, Waiting::Task(Some(id(1)))),
        ];
        assert_eq!(cycle_ids(&tasks), Vec::<Vec<u64>>::new());
    }

    /// Task `n` has handle `n * 10` and settles future `n * 100`.
    fn snapshot(waits: Vec<RawWait>, blocked_by: Vec<(u64, u64)>) -> RawSnapshot {
        let tasks = (1..)
            .zip(waits)
            .map(|(n, wait)| RawTaskSnapshot {
                handle: n * 10,
                id: NonZeroU64::new(n).unwrap(),
                is_root: n == 1,
                settles_future_id: u32::try_from(n * 100).ok(),
                spawn_name: Some(Arc::from("job")),
                spawn_pc: 0,
                wait,
                raw_frames: Vec::new(),
            })
            .collect();
        RawSnapshot { tasks, blocked_by }
    }

    #[test]
    fn report_holds_only_what_the_future_waits_for() {
        let raw = || {
            snapshot(
                vec![
                    RawWait::Futures(vec![20]),
                    RawWait::Keys(Vec::new()),
                    RawWait::Futures(vec![20, 40, 0]),
                    RawWait::Running,
                    RawWait::Futures(vec![0]),
                ],
                vec![(20, 30), (20, 10), (20, 999)],
            )
        };
        assert_eq!(TaskReport::holding_up(raw(), 7).to_string(), "");
        assert_eq!(
            TaskReport::holding_up(raw(), 500).to_string(),
            "1 task still running:\ntask 5 (spawned in job), awaiting a future\n"
        );
        assert_eq!(
            TaskReport::holding_up(raw(), 200).to_string(),
            "4 tasks still running:\n\
             task 1 (called from the host), awaiting task 2\n\
             task 2 (spawned in job), waiting for a key held by task 1, task 3\n\
             task 3 (spawned in job), awaiting the first of task 2, task 4\n\
             task 4 (spawned in job), running\n\
             deadlock: task 1 awaits task 2, which waits for a key held by task 1\n"
        );
    }
}
