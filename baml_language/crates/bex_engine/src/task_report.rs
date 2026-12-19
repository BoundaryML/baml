use std::{
    collections::{HashMap, HashSet},
    fmt,
    num::NonZeroU64,
    sync::Arc,
};

use bex_external_types::BexExternalValue;
use bex_vm::StackFrame;
use bex_vm_types::{SysOp, types::FutureId};

#[derive(Clone, Debug)]
pub(crate) enum Parked {
    Starting,
    SysOp(SysOp),
    Await(FutureId),
    AwaitAny(Vec<FutureId>),
}

#[derive(Clone, Debug)]
pub struct StuckTask {
    pub id: NonZeroU64,
    pub origin: Option<Arc<str>>,
    pub waiting: Waiting,
    pub frames: Vec<StackFrame>,
    pub(crate) settles: Option<FutureId>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Waiting {
    Running,
    Starting,
    Keys(Vec<NonZeroU64>),
    Slot,
    Task(Option<NonZeroU64>),
    AnyTask(Vec<NonZeroU64>),
    SysOp(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitsOn {
    Key,
    Await,
}

#[derive(Clone, Debug, Default)]
pub struct TaskReport {
    pub tasks: Vec<StuckTask>,
    pub deadlocks: Vec<Vec<(NonZeroU64, WaitsOn)>>,
}

pub(crate) struct SeenTask {
    pub id: NonZeroU64,
    pub settles: Option<FutureId>,
    pub parked: Option<Parked>,
    pub frames: Vec<StackFrame>,
}

impl TaskReport {
    pub(crate) fn build(
        seen: Vec<SeenTask>,
        origins: &HashMap<FutureId, Arc<str>>,
        blocked_by: &[(NonZeroU64, NonZeroU64)],
    ) -> Self {
        let settler: HashMap<FutureId, NonZeroU64> = seen
            .iter()
            .filter_map(|task| task.settles.map(|future| (future, task.id)))
            .collect();
        let mut tasks: Vec<StuckTask> = seen
            .into_iter()
            .map(|task| {
                let waiting = match task.parked {
                    None => Waiting::Running,
                    Some(Parked::Starting) => Waiting::Starting,
                    Some(Parked::SysOp(op)) => match op {
                        SysOp::BamlSyncWait => Waiting::Keys(
                            blocked_by
                                .iter()
                                .filter(|(waiter, _)| *waiter == task.id)
                                .map(|(_, holder)| *holder)
                                .collect(),
                        ),
                        SysOp::BamlSyncWaitPermit => Waiting::Slot,
                        op => Waiting::SysOp(op.path()),
                    },
                    Some(Parked::Await(future)) => Waiting::Task(settler.get(&future).copied()),
                    Some(Parked::AwaitAny(futures)) => match futures.as_slice() {
                        [future] => Waiting::Task(settler.get(future).copied()),
                        futures => Waiting::AnyTask(
                            futures
                                .iter()
                                .filter_map(|future| settler.get(future).copied())
                                .collect(),
                        ),
                    },
                };
                StuckTask {
                    id: task.id,
                    settles: task.settles,
                    origin: task
                        .settles
                        .and_then(|future| origins.get(&future).cloned()),
                    waiting,
                    frames: task
                        .frames
                        .into_iter()
                        .filter(|frame| !frame.is_builtin() && !frame.file_path.is_empty())
                        .collect(),
                }
            })
            .collect();
        tasks.sort_by_key(|task| task.id);
        let deadlocks = find_cycles(&tasks);
        Self { tasks, deadlocks }
    }

    pub fn is_empty(&self) -> bool {
        self.tasks.is_empty()
    }

    pub(crate) fn holding_up(&self, future: FutureId) -> Self {
        let Some(first) = self.task_settling(future) else {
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

    pub(crate) fn task_settling(&self, future: FutureId) -> Option<&StuckTask> {
        self.tasks.iter().find(|task| task.settles == Some(future))
    }
}

impl StuckTask {
    pub(crate) fn stack_trace_value(&self) -> BexExternalValue {
        const FRAME: &str = "baml.errors.StackFrame";
        let frames = self
            .frames
            .iter()
            .map(|frame| BexExternalValue::Instance {
                class_name: FRAME.to_string(),
                type_args: Vec::new(),
                fields: indexmap::indexmap! {
                    "file".to_string() => BexExternalValue::String(frame.file_path.as_str().into()),
                    "line".to_string() => BexExternalValue::Int(
                        i64::try_from(frame.error_line).unwrap_or(i64::MAX),
                    ),
                    "function_name".to_string() =>
                        BexExternalValue::String(frame.function_name.as_str().into()),
                },
            })
            .collect();
        BexExternalValue::Instance {
            class_name: "baml.errors.StackTrace".to_string(),
            type_args: Vec::new(),
            fields: indexmap::indexmap! {
                "frames".to_string() => BexExternalValue::Array {
                    element_type: baml_type::RealizedTy::Class(
                        bex_external_types::WireHead::Static(
                            baml_type::TypeName::from_dotted_path(FRAME),
                        ),
                        Box::new([]),
                    ),
                    items: frames,
                },
            },
        }
    }
}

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

const MAX_CYCLES: usize = 16;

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
        for frame in &self.frames {
            writeln!(
                f,
                "  File \"{}\", line {}, in {}",
                frame.file_path, frame.error_line, frame.function_name
            )?;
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
