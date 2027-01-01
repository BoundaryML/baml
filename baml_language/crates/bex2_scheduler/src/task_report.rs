use std::{
    collections::{HashMap, HashSet},
    ffi::c_void,
    fmt,
    num::NonZeroU64,
    ptr,
    sync::{Arc, atomic::Ordering},
};

use baml_words::SCOPE;
#[cfg(not(stackless))]
use bex2_abi::AnchorSegment;
use bex2_abi::{FUTURE_PENDING, OSWorker, array_storage_data_ptr, value_as_raw_ptr, value_layout};
use bex2_heap_types::{ArrayObject, ObjectLayout, Value};

#[cfg(not(stackless))]
use crate::task::SwitchFrame;
use crate::{
    future::{future_status, value_as_future},
    scheduler::BexScheduler,
    sync::snapshot_array_len_and_storage,
    task::{ActiveWait, BexTask},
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
    pub settles: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Waiting {
    Running,
    Starting,
    Slot,
    /// The task that settles the future it awaits; `None` when no task does
    /// (a future from the host, or one already settling).
    Task(Option<NonZeroU64>),
    AnyTask(Vec<NonZeroU64>),
    /// At the end of a `scope` with these tasks.
    Scope(Vec<NonZeroU64>),
    /// The task that has the lock it waits for.
    Lock(Option<NonZeroU64>),
    SysOp(&'static str),
}

impl Waiting {
    /// The tasks it waits for.
    fn tasks(&self) -> &[NonZeroU64] {
        match self {
            Self::AnyTask(ids) | Self::Scope(ids) => ids,
            Self::Task(Some(id)) | Self::Lock(Some(id)) => std::slice::from_ref(id),
            _ => &[],
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct TaskReport {
    pub tasks: Vec<StuckTask>,
    /// Each cycle once, starting from its lowest task id: every task awaits the
    /// next, and the last one awaits the first.
    pub deadlocks: Vec<Vec<NonZeroU64>>,
}

impl TaskReport {
    #[must_use]
    pub fn holding_up(&self, future_id: u32) -> Self {
        self.task_settling(future_id)
            .map_or_else(Self::default, |task| self.from_task(task.id))
    }

    /// The task `first` and every one it waits for.
    #[must_use]
    pub fn from_task(&self, first: NonZeroU64) -> Self {
        let mut keep = HashSet::from([first]);
        let mut pending = vec![first];
        while let Some(id) = pending.pop() {
            let task = self.tasks.iter().find(|task| task.id == id);
            let next = task.map_or(&[][..], |task| task.waiting.tasks());
            pending.extend(next.iter().filter(|id| keep.insert(**id)));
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

    pub fn task_settling(&self, future_id: u32) -> Option<&StuckTask> {
        self.tasks
            .iter()
            .find(|task| task.settles == Some(future_id))
    }

    pub(crate) fn from_raw_snapshot(raw: Vec<RawTaskSnapshot>) -> Self {
        let handle_to_id: HashMap<u64, NonZeroU64> =
            raw.iter().map(|t| (t.task_handle, t.id)).collect();

        let mut tasks: Vec<StuckTask> = raw
            .into_iter()
            .map(|task| {
                let waiting = match task.wait {
                    RawWait::Running => Waiting::Running,
                    RawWait::Starting => Waiting::Starting,
                    RawWait::Admission | RawWait::SemaphorePermit => Waiting::Slot,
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
                    RawWait::Scope(handles) => Waiting::Scope(
                        handles
                            .iter()
                            .filter_map(|handle| handle_to_id.get(handle).copied())
                            .collect(),
                    ),
                    RawWait::Lock(holder) => Waiting::Lock(handle_to_id.get(&holder).copied()),
                    RawWait::Message(path) | RawWait::SysOp(path) => Waiting::SysOp(path),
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

/// Each simple cycle of "waits on", once, from its lowest task id. A
/// single await, a lock or a task of its `scope` is a link: the task cannot go
/// on until that one does. A semaphore slot or a wait for the first of several futures is not:
/// any of several tasks could free it.
fn find_cycles(tasks: &[StuckTask]) -> Vec<Vec<NonZeroU64>> {
    let links: HashMap<NonZeroU64, Vec<NonZeroU64>> = tasks
        .iter()
        .map(|task| {
            let next = match &task.waiting {
                Waiting::AnyTask(_) => &[],
                waiting => waiting.tasks(),
            };
            (task.id, next.to_vec())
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
    links: &HashMap<NonZeroU64, Vec<NonZeroU64>>,
    cycles: &mut Vec<Vec<NonZeroU64>>,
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
    let mut path: Vec<NonZeroU64> = Vec::new();
    let mut stack = vec![Frame {
        task: start,
        next_link: 0,
        reached_start: false,
    }];
    while let Some(&frame) = stack.last() {
        let top = stack.len() - 1;
        if let Some(&next) = links_of(frame.task).get(frame.next_link) {
            stack[top].next_link += 1;
            if next == start {
                path.push(frame.task);
                cycles.push(path.clone());
                path.pop();
                stack[top].reached_start = true;
                if cycles.len() >= MAX_CYCLES {
                    return;
                }
            } else if next > start && blocked.insert(next) {
                path.push(frame.task);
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
            for &next in links_of(frame.task) {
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

impl fmt::Display for TaskReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.write(f, "still running")
    }
}

impl TaskReport {
    /// Why its tasks can never go on.
    pub(crate) fn why_stuck(&self) -> String {
        struct Stuck<'a>(&'a TaskReport);
        impl fmt::Display for Stuck<'_> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.write(f, "can never go on")
            }
        }
        Stuck(self).to_string().trim_end().to_owned()
    }

    /// The report, which starts by saying how its tasks are.
    fn write(&self, f: &mut fmt::Formatter<'_>, how: &str) -> fmt::Result {
        let count = self.tasks.len();
        if count == 0 {
            return Ok(());
        }
        let tasks = if count == 1 { "task" } else { "tasks" };
        writeln!(f, "{count} {tasks} {how}:")?;
        for task in &self.tasks {
            write!(f, "{task}")?;
        }
        for cycle in &self.deadlocks {
            write!(f, "deadlock: task {}", cycle[0])?;
            for (i, id) in cycle.iter().enumerate() {
                let next = cycle.get(i + 1).unwrap_or(&cycle[0]);
                let which = if i == 0 { "" } else { ", which" };
                let task = self.tasks.iter().find(|task| task.id == *id);
                write!(f, "{which} ")?;
                match task.map(|task| &task.waiting) {
                    Some(Waiting::Lock(_)) => write!(f, "waits for a lock that is held by")?,
                    Some(Waiting::Scope(_)) => write!(f, "ends a `{SCOPE}` with")?,
                    _ => write!(f, "awaits")?,
                }
                write!(f, " task {next}")?;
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
            Waiting::Slot => write!(f, "waiting for a semaphore slot"),
            Waiting::Task(Some(id)) => write!(f, "awaiting task {id}"),
            Waiting::Task(None) => write!(f, "awaiting a future"),
            Waiting::AnyTask(ids) if ids.is_empty() => write!(f, "awaiting futures"),
            Waiting::AnyTask(ids) => write!(f, "awaiting the first of {}", tasks(ids)),
            Waiting::Scope(ids) => write!(f, "at the end of a `{SCOPE}` with {}", tasks(ids)),
            Waiting::Lock(Some(id)) => write!(f, "waiting for a lock that is held by task {id}"),
            Waiting::Lock(None) => write!(f, "waiting for a lock"),
            Waiting::SysOp(path) => write!(f, "in {path}"),
        }
    }
}

pub(crate) enum RawWait {
    Running,
    Starting,
    SingleFuture(u64),
    AwaitAny(Vec<u64>),
    SemaphorePermit,
    /// A slot for a task that has not started.
    Admission,
    /// The tasks of the `scope` it is at the end of.
    Scope(Vec<u64>),
    /// The task that has the lock.
    Lock(u64),
    /// Something that another task sends or takes.
    Message(&'static str),
    SysOp(&'static str),
}

#[cfg(not(stackless))]
type RawFrames = Vec<usize>;
#[cfg(stackless)]
type RawFrames = Vec<u32>;

pub(crate) struct RawTaskSnapshot {
    pub(crate) task_handle: u64,
    pub(crate) id: NonZeroU64,
    is_root: bool,
    settles_future_id: Option<u32>,
    spawn_name: Option<Arc<str>>,
    spawn_pc: usize,
    wait: RawWait,
    raw_frames: RawFrames,
}

/// Initiator worker's own stack anchor captured before taking `&mut worker.0`
/// into `with_stop_the_world`, avoiding any raw-pointer aliasing with the
/// exclusive mutator borrow.
pub(crate) struct InitiatorCtx {
    worker_ptr: *const c_void,
    #[cfg(not(stackless))]
    anchor_head: *const AnchorSegment,
    #[cfg(stackless)]
    top_fp: usize,
}

impl InitiatorCtx {
    pub(crate) fn from_worker(worker: &OSWorker) -> Self {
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

unsafe fn pending_future_identity_id(task: &BexTask, task_handle: u64) -> Option<u32> {
    let fut = value_as_future(task.future)?;
    let fut_task_handle = unsafe { (*fut).task.load(Ordering::Acquire) };
    if fut_task_handle != task_handle || unsafe { future_status(fut) } != FUTURE_PENDING {
        return None;
    }
    let id = unsafe { (*fut).identity_id.load(Ordering::Acquire) };
    (id != 0).then_some(id)
}

pub(crate) unsafe fn extract_raw_wait(task: &BexTask) -> RawWait {
    if let Some(scope) = &task.notes.scope {
        return RawWait::Scope(scope.tasks.clone());
    }
    if !task.has_started && matches!(task.active_wait, ActiveWait::None) {
        return RawWait::Starting;
    }
    match &task.active_wait {
        ActiveWait::None => RawWait::Running,
        ActiveWait::SpawnSemaphores { .. } => RawWait::Admission,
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
        ActiveWait::SemaphorePermit { .. } => RawWait::SemaphorePermit,
        ActiveWait::Sleep { .. } => RawWait::SysOp("baml.sys._sleep"),
        ActiveWait::ChannelWait { channel, .. } if channel.holder() != 0 => {
            RawWait::Lock(channel.holder())
        }
        ActiveWait::ChannelWait { is_send, .. } => RawWait::Message(if *is_send {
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

/// The tasks that settle the pending futures of the list `futures`.
pub(crate) fn settlers_of(futures: Value) -> Vec<u64> {
    // SAFETY: A live value of the running task.
    if unsafe { value_layout(futures) } != Some(ObjectLayout::Array) {
        return Vec::new();
    }
    let list = value_as_raw_ptr(futures).cast::<ArrayObject>();
    // SAFETY: `list` is a live array.
    let (len, storage) = unsafe { snapshot_array_len_and_storage(list) };
    let pending = (0..len).filter_map(|i| {
        // SAFETY: `i` is an index of the array.
        value_as_future(unsafe {
            let data = array_storage_data_ptr(storage.addr().as_ptr().cast::<u8>());
            (*data.add(i)).get_relaxed()
        })
    });
    let settlers = pending.filter_map(|future| {
        // SAFETY: A future of a live array.
        let (status, task) = unsafe {
            (
                future_status(future),
                (*future).task.load(Ordering::Acquire),
            )
        };
        (status == FUTURE_PENDING && task != 0).then_some(task)
    });
    settlers.collect()
}

impl BexScheduler {
    pub(crate) unsafe fn snapshot_tasks_under_stw(
        &self,
        initiator: &InitiatorCtx,
    ) -> Vec<RawTaskSnapshot> {
        let mut tasks = Vec::new();
        // SAFETY: Called under Stop-The-World with all mutators paused.
        unsafe {
            self.tasks.for_each_live_task(|task| {
                let t = &*task;
                if t.is_finalizer {
                    return;
                }
                let task_handle = t.handle();
                let raw_id = self.current_task_id(task);
                let id = NonZeroU64::new(raw_id).unwrap_or(NonZeroU64::MIN);
                let settles_future_id = pending_future_identity_id(t, task_handle);
                let wait = extract_raw_wait(t);
                let raw_frames = collect_task_raw_frames(task, initiator);
                tasks.push(RawTaskSnapshot {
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
        tasks
    }

    fn capture_stw_snapshot(&self, worker: &mut OSWorker) -> Vec<RawTaskSnapshot> {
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

    pub fn task_report_for_future(&self, worker: &mut OSWorker, future_id: i64) -> String {
        let Some(target_id) = u32::try_from(future_id).ok().filter(|&id| id != 0) else {
            return String::new();
        };
        let raw = self.capture_stw_snapshot(worker);
        if !raw.iter().any(|t| t.settles_future_id == Some(target_id)) {
            return String::new();
        }
        let report = TaskReport::from_raw_snapshot(raw);
        report.holding_up(target_id).to_string()
    }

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
