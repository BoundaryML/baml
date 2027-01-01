//! Tasks that can never go on: each waits for something that only tasks like
//! it could do.
//!
//! The watchdog asks for a look when a task has begun to wait, or ended, since
//! the last one. A worker then stops the world, finds the largest set of tasks
//! that only wait for each other, and lets the innermost scope around them
//! throw a `baml.panics.Stuck`.

use std::{
    collections::{HashMap, HashSet},
    num::NonZeroU64,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use bex2_abi::{OSWorker, value_from_parts};

use crate::{
    scheduler::{BexScheduler, monotonic_now_ns},
    task::{ActiveWait, BexTask, TASK_PARKED},
    task_report::{
        InitiatorCtx, RawTaskSnapshot, RawWait, TaskReport, extract_raw_wait, settlers_of,
    },
};

/// How long to rest after a look, as a multiple of the time it took.
const REST_PER_LOOK: u64 = 100;

/// The longest rest of a program that always changes.
const MAX_REST_NS: u64 = 500_000_000;

/// The longest rest after a slow look.
const MAX_REST_AFTER_SLOW_LOOK_NS: u64 = 5_000_000_000;

/// What the tasks wait for, filled in once the world runs again.
pub type WhyStuck = Arc<OnceLock<String>>;

/// The tasks a `scope` waits for.
pub struct ScopeWait {
    pub tasks: Vec<u64>,
    /// An error is leaving the scope, and its tasks are cancelled: it has
    /// nothing else to throw.
    pub is_left: bool,
}

/// What a task is to the other ones while it waits.
#[derive(Default)]
#[allow(clippy::struct_excessive_bools)]
pub struct WaitNotes {
    /// The `scope` it is at the end of.
    pub scope: Option<ScopeWait>,
    /// Nobody waits for what this task does, such as a timer of the test
    /// runner.
    pub is_bystander: bool,
    /// A `scope` waits for it.
    pub is_in_scope: bool,
    /// Whether the next task that this one spawns is in a `scope`.
    pub spawns_into_scope: bool,
    /// A `CancelToken` can cancel it.
    pub has_token: bool,
    /// Why its wait is over, though nothing it waited for came.
    pub stuck: Option<WhyStuck>,
}

/// When to look.
#[derive(Default)]
pub struct StuckWatch {
    /// A wait began or a task ended since the last look.
    has_changed: AtomicBool,
    #[cfg(not(stackless))]
    is_due: AtomicBool,
    not_before_ns: AtomicU64,
    /// How long to rest after the next look. It grows while there is always
    /// something new, so a busy program is not stopped all the time.
    rest_ns: AtomicU64,
    /// No host can call into the program: what its tasks don't do, nobody does.
    stands_alone: AtomicBool,
}

impl StuckWatch {
    /// Reads first, so that the workers don't fight over the flag.
    #[inline]
    pub(crate) fn note_change(&self) {
        if !self.has_changed.load(Ordering::Relaxed) {
            self.has_changed.store(true, Ordering::Release);
        }
    }

    /// Whether a worker should look now. Asked once per tick of the watchdog.
    #[cfg(not(stackless))]
    pub(crate) fn tick(&self, now_ns: u64) -> bool {
        if !self.has_changed.load(Ordering::Relaxed) {
            self.rest_ns.store(0, Ordering::Relaxed);
            return false;
        }
        if now_ns < self.not_before_ns.load(Ordering::Relaxed) {
            return false;
        }
        self.is_due.store(true, Ordering::Release);
        true
    }

    fn note_look(&self, took: u64, has_found: bool) {
        let rest = if has_found {
            0
        } else {
            self.rest_ns.load(Ordering::Relaxed)
        };
        let rest = (rest.max(took) * 2)
            .min(MAX_REST_NS)
            .max(took.saturating_mul(REST_PER_LOOK))
            .min(MAX_REST_AFTER_SLOW_LOOK_NS);
        self.rest_ns.store(rest, Ordering::Relaxed);
        self.not_before_ns
            .store(monotonic_now_ns().saturating_add(rest), Ordering::Relaxed);
    }
}

/// What has to happen for a task to go on.
enum Needs {
    /// Nothing a task has to do.
    Nothing,
    /// One of these tasks goes on.
    OneOf(Vec<u64>),
    /// All of these tasks go on.
    AllOf(Vec<u64>),
    /// Any other task goes on: a message may come from everywhere.
    Anyone,
}

struct Waiting {
    task: *mut BexTask,
    needs: Needs,
    /// Another task can also end its wait, by a cancel.
    can_be_cancelled: bool,
    spawned_by: u64,
    is_bystander: bool,
    is_in_scope: bool,
    /// The tasks of the scope it is at the end of, and whether an error leaves
    /// it.
    scope: Option<(HashSet<u64>, bool)>,
}

impl Waiting {
    /// # Safety
    /// The world is stopped.
    unsafe fn of(task: *mut BexTask) -> Self {
        // SAFETY: The world is stopped, so nobody else uses `task`.
        let t = unsafe { &*task };
        // One that is awake by now has what it waited for.
        let needs = if t.state(Ordering::Acquire) != TASK_PARKED {
            Needs::Nothing
        } else {
            // SAFETY: The world is stopped.
            match unsafe { extract_raw_wait(t) } {
                RawWait::SingleFuture(task) => Needs::OneOf(vec![task]),
                RawWait::AwaitAny(tasks) => Needs::OneOf(tasks),
                RawWait::Scope(tasks) => Needs::AllOf(tasks),
                RawWait::Lock(holder) => Needs::OneOf(vec![holder]),
                RawWait::SemaphorePermit | RawWait::Admission => Needs::Anyone,
                RawWait::Message(_) => match &t.active_wait {
                    ActiveWait::ChannelWait {
                        deadline_ns: 0 | u64::MAX,
                        ..
                    } => Needs::Anyone,
                    _ => Needs::Nothing,
                },
                RawWait::Running | RawWait::Starting | RawWait::SysOp(_) => Needs::Nothing,
            }
        };
        Self {
            task,
            needs,
            can_be_cancelled: t.notes.has_token && !t.active_wait.is_shielded(),
            spawned_by: t.spawned_by,
            is_bystander: t.notes.is_bystander,
            is_in_scope: t.notes.is_in_scope,
            scope: (t.notes.scope.as_ref())
                .map(|scope| (scope.tasks.iter().copied().collect(), scope.is_left)),
        }
    }
}

/// Which of `tasks` can never go on: the largest set in which each needs only
/// tasks of the set. `outside`: something else may send a message too.
fn stuck_among(tasks: &HashMap<u64, Waiting>, outside: bool) -> HashSet<u64> {
    let mut stuck: HashSet<u64> = tasks.keys().copied().collect();
    let mut needed_by: HashMap<u64, Vec<u64>> = HashMap::new();
    let mut left: HashMap<u64, usize> = HashMap::new();
    let mut need_anyone = Vec::new();
    let mut free = Vec::new();
    let mut bystanders = Vec::new();
    for (&task, waiting) in tasks {
        if waiting.can_be_cancelled {
            if outside {
                free.push(task);
            } else {
                need_anyone.push(task);
            }
        }
        match &waiting.needs {
            Needs::Nothing if waiting.is_bystander => bystanders.push(task),
            Needs::Nothing => free.push(task),
            // A future that no task settles may settle any time.
            Needs::OneOf(others) if others.iter().any(|other| !tasks.contains_key(other)) => {
                free.push(task);
            }
            Needs::OneOf(others) => {
                for &other in others {
                    needed_by.entry(other).or_default().push(task);
                }
            }
            Needs::AllOf(others) => {
                // One that is gone is done.
                let others = others.iter().filter(|other| tasks.contains_key(other));
                let mut count = 0;
                for &other in others {
                    needed_by.entry(other).or_default().push(task);
                    count += 1;
                }
                left.insert(task, count);
                if count == 0 {
                    free.push(task);
                }
            }
            Needs::Anyone if outside => free.push(task),
            Needs::Anyone => need_anyone.push(task),
        }
    }
    // What frees a task through a bystander may not send the others a message:
    // they come last, and free only who waits for them.
    for from_bystanders in [false, true] {
        if from_bystanders {
            free = std::mem::take(&mut bystanders);
            need_anyone.clear();
        }
        while let Some(task) = free.pop() {
            if !stuck.remove(&task) {
                continue;
            }
            free.append(&mut need_anyone);
            for &other in needed_by.get(&task).into_iter().flatten() {
                match left.get_mut(&other) {
                    Some(count) => {
                        *count -= 1;
                        if *count == 0 {
                            free.push(other);
                        }
                    }
                    None => free.push(other),
                }
            }
        }
    }
    stuck
}

/// Stands for all stuck tasks where a task needs any of them. No task has this
/// handle, and it isn't 0, which a task without a spawner has.
const ANYONE: u64 = u64::MAX;

/// Which others each of the `stuck` tasks needs.
fn needs_among(tasks: &HashMap<u64, Waiting>, stuck: &HashSet<u64>) -> HashMap<u64, Vec<u64>> {
    let mut all_needs = HashMap::from([(ANYONE, stuck.iter().copied().collect())]);
    for task in stuck {
        let waiting = &tasks[task];
        let mut needs = match &waiting.needs {
            Needs::Nothing => Vec::new(),
            Needs::OneOf(others) | Needs::AllOf(others) => {
                let others = others.iter().copied();
                others.filter(|other| stuck.contains(other)).collect()
            }
            Needs::Anyone => vec![ANYONE],
        };
        if waiting.can_be_cancelled {
            needs.push(ANYONE);
        }
        all_needs.insert(*task, needs);
    }
    all_needs
}

/// The circles at the bottom of `needs`: whoever only waits for one of them
/// goes on once it is broken. Tarjan's search for strongly connected
/// components, without recursion.
fn circles(needs: &HashMap<u64, Vec<u64>>) -> Vec<HashSet<u64>> {
    let mut circles = Vec::new();
    // When the search came to a task, and the circle it turned out to be in.
    let mut found_at: HashMap<u64, usize> = HashMap::new();
    let mut circle_of: HashMap<u64, usize> = HashMap::new();
    let mut count = 0;
    let mut open = Vec::new();
    for &start in needs.keys() {
        if found_at.contains_key(&start) {
            continue;
        }
        found_at.insert(start, found_at.len());
        open.push(start);
        // Each task with the next one it needs to look at, and the earliest
        // open task it gets to.
        let mut path = vec![(start, 0, found_at[&start])];
        while let Some((task, next, earliest)) = path.last_mut() {
            if let Some(&other) = needs[&*task].get(*next) {
                *next += 1;
                match found_at.get(&other) {
                    Some(&at) if !circle_of.contains_key(&other) => *earliest = at.min(*earliest),
                    Some(_) => {}
                    None => {
                        let at = found_at.len();
                        found_at.insert(other, at);
                        open.push(other);
                        path.push((other, 0, at));
                    }
                }
                continue;
            }
            let (task, earliest) = (*task, *earliest);
            path.pop();
            if let Some((_, _, before)) = path.last_mut() {
                *before = earliest.min(*before);
            }
            if earliest != found_at[&task] {
                continue;
            }
            let first = open.iter().rposition(|&open| open == task).unwrap_or(0);
            let circle: HashSet<u64> = open.drain(first..).collect();
            circle_of.extend(circle.iter().map(|&task| (task, count)));
            count += 1;
            let mut others = circle.iter().flat_map(|task| &needs[task]);
            if others.all(|other| circle.contains(other)) {
                circles.push(circle);
            }
        }
    }
    circles
}

/// The tasks that wait for one of `reached`, in any number of steps, and these.
fn who_waits_for(needs: &HashMap<u64, Vec<u64>>, reached: Vec<u64>) -> HashSet<u64> {
    let mut needed_by: HashMap<u64, Vec<u64>> = HashMap::new();
    for (&task, others) in needs {
        for &other in others {
            needed_by.entry(other).or_default().push(task);
        }
    }
    let mut waits = HashSet::new();
    let mut open = reached;
    while let Some(task) = open.pop() {
        if waits.insert(task) {
            open.extend(needed_by.get(&task).into_iter().flatten());
        }
    }
    waits
}

/// The stuck tasks whose wait ends with an error. For each circle that is the
/// innermost scope around it, at its end. Where an error leaves that scope
/// already it is the tasks of the circle, as it is without any scope.
fn who_throws(tasks: &HashMap<u64, Waiting>, stuck: &HashSet<u64>) -> HashSet<u64> {
    let needs = needs_among(tasks, stuck);
    let mut throws = HashSet::new();
    // Tasks that have to go on, wherever they are.
    let mut must_go_on = HashSet::new();
    // The same for those that wait for a circle of their own scope, and the
    // circles that break only if they do.
    let mut behind = HashSet::new();
    let mut need_those_behind = Vec::new();
    for circle in circles(&needs) {
        let members = circle.iter().filter(|&&task| task != ANYONE);
        let spawners: HashSet<u64> = (members.clone())
            .map(|task| tasks[task].spawned_by)
            .collect();
        // Whether a scope around it gets to its end by itself.
        let mut breaks_later = false;
        for &task in members.filter(|task| !spawners.contains(task)) {
            let around = tasks[&task].spawned_by;
            let scope = tasks.get(&around).and_then(|around| around.scope.as_ref());
            let is_around_stuck = stuck.contains(&around);
            match scope {
                Some((waits_for, true)) if waits_for.contains(&task) => {
                    throws.insert(task);
                }
                Some((waits_for, false)) if waits_for.contains(&task) && is_around_stuck => {
                    throws.insert(around);
                }
                _ if circle.contains(&around) => {
                    must_go_on.insert(around);
                }
                _ if !tasks[&task].is_in_scope => {
                    throws.insert(task);
                }
                _ if is_around_stuck => {
                    behind.insert(around);
                }
                _ => breaks_later = true,
            }
        }
        if !breaks_later {
            need_those_behind.extend(circle);
        }
    }
    if throws.is_empty() && must_go_on.is_empty() {
        let waits = who_waits_for(&needs, need_those_behind);
        must_go_on.extend(behind.intersection(&waits));
    }
    throws.extend(end_the_waits_of(must_go_on, tasks, stuck));
    throws
}

/// Who throws so that the tasks of `must_go_on` do. One that an error makes
/// leave a scope has to wait for its tasks, so these throw instead.
fn end_the_waits_of(
    must_go_on: HashSet<u64>,
    tasks: &HashMap<u64, Waiting>,
    stuck: &HashSet<u64>,
) -> HashSet<u64> {
    let mut throws = HashSet::new();
    let mut seen = HashSet::new();
    let mut open: Vec<u64> = must_go_on.into_iter().collect();
    while let Some(task) = open.pop() {
        if !seen.insert(task) {
            continue;
        }
        if let Some((waits_for, true)) = &tasks[&task].scope {
            open.extend(waits_for.intersection(stuck));
        } else {
            throws.insert(task);
        }
    }
    throws
}

/// A stuck task whose wait ends with an error.
struct EndedWait {
    task: *mut BexTask,
    generation: u32,
    id: NonZeroU64,
    why: WhyStuck,
}

impl BexScheduler {
    /// Says that no host can call into the program while it runs.
    pub fn stands_alone(&self) {
        self.stuck_watch.stands_alone.store(true, Ordering::Release);
    }

    /// Looks for tasks that are stuck, when the watchdog asked for it.
    #[inline]
    #[cfg(not(stackless))]
    pub(crate) fn look_for_stuck_tasks(&self, worker: &mut OSWorker) {
        if self.stuck_watch.is_due.load(Ordering::Relaxed)
            && self.stuck_watch.is_due.swap(false, Ordering::AcqRel)
        {
            self.end_stuck_waits(worker);
        }
    }

    /// Looks for stuck tasks now if anything changed, and returns whether one
    /// of them goes on.
    #[cfg(stackless)]
    pub(crate) fn look_for_stuck_tasks_when_idle(&self, worker: &mut OSWorker) -> bool {
        self.stuck_watch.has_changed.load(Ordering::Relaxed) && self.end_stuck_waits(worker)
    }

    /// Returns whether the wait of a task ended.
    #[cold]
    fn end_stuck_waits(&self, worker: &mut OSWorker) -> bool {
        let watch = &self.stuck_watch;
        watch.has_changed.store(false, Ordering::SeqCst);
        let outside = !watch.stands_alone.load(Ordering::Acquire);
        let safepoint = Arc::clone(&worker.runtime().safepoint);
        let (took, (ended, stuck)) = loop {
            let initiator = InitiatorCtx::from_worker(worker);
            let look = safepoint.with_stop_the_world(&mut worker.0, |_stw| {
                let start = monotonic_now_ns();
                // SAFETY: The world is stopped while the closure runs.
                let found = unsafe { self.mark_stuck(&initiator, outside) };
                (monotonic_now_ns().saturating_sub(start), found)
            });
            if let Some(look) = look {
                break look;
            }
        };
        let report = TaskReport::from_raw_snapshot(stuck);
        for ended in &ended {
            let _ = ended.why.set(report.from_task(ended.id).why_stuck());
            self.wake_task(ended.task, ended.generation);
        }
        watch.note_look(took, !ended.is_empty());
        !ended.is_empty()
    }

    /// Ends the waits of the stuck tasks that throw. Returns those, and where
    /// all the stuck tasks are.
    ///
    /// # Safety
    /// The world is stopped.
    unsafe fn mark_stuck(
        &self,
        initiator: &InitiatorCtx,
        outside: bool,
    ) -> (Vec<EndedWait>, Vec<RawTaskSnapshot>) {
        let mut tasks = HashMap::new();
        // SAFETY: The world is stopped.
        unsafe {
            self.tasks.for_each_live_task(|task| {
                let has_nothing_to_finalize =
                    matches!((*task).active_wait, ActiveWait::FinalizerQueue)
                        && (*task).state(Ordering::Acquire) == TASK_PARKED;
                if !has_nothing_to_finalize {
                    tasks.insert((*task).handle(), Waiting::of(task));
                }
            });
        }
        let stuck = stuck_among(&tasks, outside);
        if stuck.is_empty() {
            return (Vec::new(), Vec::new());
        }
        // SAFETY: The world is stopped.
        let mut report = unsafe { self.snapshot_tasks_under_stw(initiator) };
        report.retain(|task| stuck.contains(&task.task_handle));
        let throws = who_throws(&tasks, &stuck);
        let ended = report
            .iter()
            .filter(|task| throws.contains(&task.task_handle));
        let ended = ended.map(|report| {
            let task = tasks[&report.task_handle].task;
            // SAFETY: The world is stopped, so nobody else uses `task`.
            let t = unsafe { &mut *task };
            let why = WhyStuck::default();
            t.notes.stuck = Some(Arc::clone(&why));
            EndedWait {
                task,
                generation: t.generation(Ordering::Acquire),
                id: report.id,
                why,
            }
        });
        (ended.collect(), report)
    }
}

/// Notes what the current task is at: the end of a scope with `tasks`
/// (`kind` 0), a scope with `tasks` that an error leaves (1), something that
/// nobody waits for (2), or the spawn of a task into a scope (3).
///
/// # Safety
/// `worker` is the live current worker.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_note_wait(
    worker: *mut OSWorker,
    tasks_hdr: u64,
    tasks_pay: u64,
    kind: i64,
) {
    // SAFETY: `worker` is the live current worker.
    let w = unsafe { &mut *worker };
    let task = w.ext.current_task.cast::<BexTask>();
    if task.is_null() {
        return;
    }
    // SAFETY: The current task is this worker's own.
    let notes = unsafe { &mut (*task).notes };
    match kind {
        2 => notes.is_bystander = true,
        3 => notes.spawns_into_scope = true,
        _ => {
            let tasks = settlers_of(value_from_parts(tasks_hdr, tasks_pay));
            notes.scope = (!tasks.is_empty()).then_some(ScopeWait {
                tasks,
                is_left: kind == 1,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use std::ptr;

    use super::*;

    fn waits(needs: Needs) -> Waiting {
        Waiting {
            task: ptr::null_mut(),
            needs,
            can_be_cancelled: false,
            spawned_by: 0,
            is_bystander: false,
            is_in_scope: false,
            scope: None,
        }
    }

    fn at_the_end_of(tasks: &[u64]) -> Waiting {
        Waiting {
            scope: Some((tasks.iter().copied().collect(), false)),
            ..waits(Needs::AllOf(tasks.to_vec()))
        }
    }

    fn inside(around: u64, waiting: Waiting) -> Waiting {
        Waiting {
            spawned_by: around,
            ..waiting
        }
    }

    fn in_scope_of(around: u64, waiting: Waiting) -> Waiting {
        Waiting {
            is_in_scope: true,
            ..inside(around, waiting)
        }
    }

    /// The stuck ones of `tasks`, numbered from 1, and the ones that throw.
    fn look(tasks: Vec<Waiting>, outside: bool) -> (Vec<u64>, Vec<u64>) {
        let tasks: HashMap<u64, Waiting> = (1..).zip(tasks).collect();
        let stuck = stuck_among(&tasks, outside);
        let mut throws: Vec<u64> = who_throws(&tasks, &stuck).into_iter().collect();
        throws.sort_unstable();
        let mut stuck: Vec<u64> = stuck.into_iter().collect();
        stuck.sort_unstable();
        (stuck, throws)
    }

    #[test]
    fn two_tasks_that_need_each_other_end_their_scope() {
        let tasks = || {
            vec![
                at_the_end_of(&[2, 3, 4]),
                inside(1, waits(Needs::Nothing)),
                inside(1, waits(Needs::OneOf(vec![4]))),
                inside(1, waits(Needs::OneOf(vec![3]))),
            ]
        };
        assert_eq!(look(tasks(), false), (vec![1, 3, 4], vec![1]));
        assert_eq!(look(tasks(), true), (vec![1, 3, 4], vec![1]));
    }

    #[test]
    fn a_wait_for_the_first_is_stuck_when_all_are() {
        let tasks = |second| {
            vec![
                waits(Needs::OneOf(vec![2, 3])),
                waits(Needs::OneOf(vec![2])),
                waits(second),
            ]
        };
        assert_eq!(look(tasks(Needs::Nothing), false).0, vec![2]);
        assert_eq!(look(tasks(Needs::OneOf(vec![2])), false).0, vec![1, 2, 3]);
    }

    #[test]
    fn a_message_comes_from_any_task_that_is_not_stuck() {
        let tasks = |other| vec![waits(Needs::Anyone), waits(Needs::Anyone), waits(other)];
        assert_eq!(look(tasks(Needs::Nothing), false).0, Vec::<u64>::new());
        assert_eq!(
            look(tasks(Needs::Anyone), false),
            (vec![1, 2, 3], vec![1, 2, 3])
        );
        assert_eq!(look(tasks(Needs::Anyone), true).0, Vec::<u64>::new());
        // A future that no task settles.
        let host = Needs::OneOf(vec![0]);
        assert_eq!(look(tasks(host), false).0, Vec::<u64>::new());
    }

    #[test]
    fn the_timer_of_a_test_sends_no_message() {
        let timer = Waiting {
            is_bystander: true,
            ..waits(Needs::Nothing)
        };
        let tasks = vec![
            waits(Needs::OneOf(vec![2, 3])),
            inside(1, waits(Needs::Anyone)),
            inside(1, timer),
        ];
        assert_eq!(look(tasks, false), (vec![2], vec![2]));
    }

    #[test]
    fn only_the_innermost_scope_throws() {
        let tasks = vec![
            at_the_end_of(&[2]),
            inside(1, at_the_end_of(&[3, 4])),
            inside(2, waits(Needs::OneOf(vec![4]))),
            inside(2, waits(Needs::OneOf(vec![3]))),
        ];
        assert_eq!(look(tasks, false), (vec![1, 2, 3, 4], vec![2]));
    }

    #[test]
    fn the_wait_of_a_defer_throws_when_the_scope_is_left() {
        let left = Waiting {
            scope: Some((HashSet::from([2, 3]), true)),
            ..waits(Needs::AllOf(vec![2, 3]))
        };
        let tasks = vec![
            left,
            inside(1, waits(Needs::OneOf(vec![3]))),
            inside(1, waits(Needs::OneOf(vec![2]))),
        ];
        assert_eq!(look(tasks, false), (vec![1, 2, 3], vec![2, 3]));
    }

    #[test]
    fn a_task_waits_until_its_scope_is_at_its_end() {
        // The body of the scope still works.
        let tasks = vec![
            waits(Needs::Nothing),
            in_scope_of(1, waits(Needs::OneOf(vec![3]))),
            in_scope_of(1, waits(Needs::OneOf(vec![2]))),
        ];
        assert_eq!(look(tasks, false), (vec![2, 3], vec![]));
        // The body is at the end of an inner scope, and task 2 isn't in that.
        let tasks = vec![
            at_the_end_of(&[3, 4]),
            in_scope_of(1, waits(Needs::OneOf(vec![3]))),
            in_scope_of(1, waits(Needs::OneOf(vec![4]))),
            in_scope_of(1, waits(Needs::OneOf(vec![3]))),
        ];
        assert_eq!(look(tasks, false), (vec![1, 2, 3, 4], vec![1]));
    }

    #[test]
    fn a_live_task_may_cancel_by_a_token() {
        let tasks = |other| {
            let cancellable = Waiting {
                can_be_cancelled: true,
                ..inside(1, waits(Needs::OneOf(vec![1])))
            };
            vec![waits(Needs::OneOf(vec![2])), cancellable, waits(other)]
        };
        assert_eq!(look(tasks(Needs::Nothing), false).0, Vec::<u64>::new());
        assert_eq!(look(tasks(Needs::Anyone), false).0, vec![1, 2, 3]);
    }

    #[test]
    fn who_waits_for_a_circle_goes_on_when_it_breaks() {
        let tasks = vec![
            waits(Needs::Nothing),
            in_scope_of(1, at_the_end_of(&[3, 4])),
            in_scope_of(2, waits(Needs::OneOf(vec![4]))),
            in_scope_of(2, waits(Needs::OneOf(vec![3]))),
            in_scope_of(1, waits(Needs::OneOf(vec![3]))),
            // Collects the result of 5, and is in no scope.
            inside(1, waits(Needs::OneOf(vec![5]))),
        ];
        assert_eq!(look(tasks, false), (vec![2, 3, 4, 5, 6], vec![2]));
    }

    #[test]
    fn a_receiver_waits_until_a_circle_is_broken() {
        let tasks = vec![
            at_the_end_of(&[2, 3]),
            in_scope_of(1, waits(Needs::Anyone)),
            in_scope_of(1, at_the_end_of(&[4, 5])),
            in_scope_of(3, waits(Needs::OneOf(vec![5]))),
            in_scope_of(3, waits(Needs::OneOf(vec![4]))),
        ];
        assert_eq!(look(tasks, false), (vec![1, 2, 3, 4, 5], vec![3]));
    }

    #[test]
    fn an_inner_scope_throws_that_waits_for_a_circle_of_the_outer_one() {
        // 2 and 3 are in the scope around the inner one, which only has 4.
        let tasks = vec![
            at_the_end_of(&[4]),
            in_scope_of(1, waits(Needs::OneOf(vec![3]))),
            in_scope_of(1, waits(Needs::OneOf(vec![2]))),
            in_scope_of(1, waits(Needs::OneOf(vec![2]))),
        ];
        assert_eq!(look(tasks, false), (vec![1, 2, 3, 4], vec![1]));
    }

    #[test]
    fn a_task_that_an_error_makes_leave_a_scope_waits_for_its_tasks() {
        let leaves = |tasks: &[u64]| Waiting {
            scope: Some((tasks.iter().copied().collect(), true)),
            ..at_the_end_of(tasks)
        };
        // 2 and 3 are in the scope around the one that 1 leaves.
        let tasks = vec![
            leaves(&[4]),
            in_scope_of(1, waits(Needs::OneOf(vec![3]))),
            in_scope_of(1, waits(Needs::OneOf(vec![2]))),
            in_scope_of(1, leaves(&[5])),
            in_scope_of(4, waits(Needs::OneOf(vec![2]))),
        ];
        assert_eq!(look(tasks, false), (vec![1, 2, 3, 4, 5], vec![5]));
    }

    #[test]
    fn a_scope_that_a_token_may_end_hides_no_other() {
        let tasks = vec![
            Waiting {
                can_be_cancelled: true,
                ..at_the_end_of(&[2, 3])
            },
            in_scope_of(1, waits(Needs::OneOf(vec![3]))),
            in_scope_of(1, waits(Needs::OneOf(vec![2]))),
            waits(Needs::Nothing),
            waits(Needs::OneOf(vec![6])),
            in_scope_of(5, waits(Needs::OneOf(vec![7]))),
            in_scope_of(5, waits(Needs::OneOf(vec![6]))),
        ];
        assert_eq!(look(tasks, false), (vec![2, 3, 5, 6, 7], vec![5]));
    }

    #[test]
    fn a_body_goes_on_when_another_scope_breaks_the_circle() {
        // 1 still works, and its scope has 2, 5 and 6.
        let tasks = vec![
            waits(Needs::Nothing),
            in_scope_of(1, waits(Needs::OneOf(vec![5]))),
            in_scope_of(2, waits(Needs::OneOf(vec![4]))),
            in_scope_of(2, waits(Needs::OneOf(vec![3]))),
            in_scope_of(1, waits(Needs::OneOf(vec![6]))),
            in_scope_of(1, waits(Needs::OneOf(vec![5]))),
        ];
        assert_eq!(look(tasks, false), (vec![2, 3, 4, 5, 6], vec![]));
    }

    #[test]
    fn two_bodies_that_wait_for_the_circle_of_the_other() {
        let tasks = vec![
            waits(Needs::OneOf(vec![5])),
            waits(Needs::OneOf(vec![3])),
            in_scope_of(1, waits(Needs::OneOf(vec![4]))),
            in_scope_of(1, waits(Needs::OneOf(vec![3]))),
            in_scope_of(2, waits(Needs::OneOf(vec![6]))),
            in_scope_of(2, waits(Needs::OneOf(vec![5]))),
        ];
        assert_eq!(look(tasks, false), (vec![1, 2, 3, 4, 5, 6], vec![1, 2]));
    }

    #[test]
    fn a_finished_scope_is_not_stuck() {
        assert_eq!(look(vec![at_the_end_of(&[7])], false).0, Vec::<u64>::new());
    }
}
