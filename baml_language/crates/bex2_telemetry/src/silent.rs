//! Trace context and handle semantics when no recording is open.

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
};

use bex2_abi::telemetry::{
    RuntimeTelemetry, TRACE_SCOPE, TraceContext, TraceOutcome, TraceRaise, TraceSelection,
};
use bex2_heap_types::Value;
use btel_types::{allocate_telemetry_id, context::Context};

use crate::context;

pub fn context_only(root: Context) -> Arc<dyn RuntimeTelemetry> {
    Arc::new(ContextOnly {
        root,
        active: AtomicBool::new(false),
        state: Mutex::default(),
    })
}

struct ContextOnly {
    root: Context,
    active: AtomicBool,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    tasks: HashMap<usize, Task>,
    spans: HashMap<u64, Context>,
}

#[derive(Default)]
struct Task {
    inherited: Context,
    selection: Option<TraceSelection>,
    frames: Vec<Frame>,
}

struct Frame {
    id: u64,
    context: Context,
    selection: Option<TraceSelection>,
    tail: bool,
}

impl Task {
    fn context(&self) -> &Context {
        self.frames
            .last()
            .map_or(&self.inherited, |frame| &frame.context)
    }
}

impl ContextOnly {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn root_task(&self) -> Task {
        Task {
            inherited: self.root.clone(),
            ..Default::default()
        }
    }
}

impl RuntimeTelemetry for ContextOnly {
    fn enter(&self, task: usize, _function: usize, _caller_pc: usize, kind: u8) -> u64 {
        if !self.active.load(Ordering::Acquire) {
            return 0;
        }
        let mut state = self.lock();
        let task = state.tasks.entry(task).or_insert_with(|| self.root_task());
        let selection = (kind != TRACE_SCOPE)
            .then(|| task.selection.take())
            .flatten();
        let context = selection.as_ref().map_or_else(
            || task.context().clone(),
            |selection| context::apply(task.context(), &selection.context),
        );
        let id = self.reserve_id();
        if task.frames.last().is_some_and(|frame| frame.tail) {
            task.frames.pop();
        }
        task.frames.push(Frame {
            id,
            context,
            selection,
            tail: false,
        });
        id
    }

    fn tail(&self, task: usize, frame: u64) {
        if let Some(top) = self
            .lock()
            .tasks
            .get_mut(&task)
            .and_then(|task| task.frames.last_mut())
            && top.id == frame
        {
            top.tail = true;
        }
    }

    unsafe fn exit(&self, task: usize, frame: u64, _outcome: TraceOutcome, _value: Value) {
        let mut state = self.lock();
        if let Some(task) = state.tasks.get_mut(&task)
            && task.frames.last().is_some_and(|top| top.id == frame)
        {
            task.frames.pop();
        }
    }

    fn unwind(&self, task: usize, _caught: bool, _raise: TraceRaise) {
        self.take_selection(task);
    }

    fn select(&self, task: usize, selection: Option<TraceSelection>) {
        if let Some(selection) = selection {
            self.active.store(true, Ordering::Release);
            self.lock()
                .tasks
                .entry(task)
                .or_insert_with(|| self.root_task())
                .selection = Some(selection);
        } else {
            self.take_selection(task);
        }
    }

    fn take_selection(&self, task: usize) -> bool {
        self.active.load(Ordering::Acquire)
            && self
                .lock()
                .tasks
                .get_mut(&task)
                .and_then(|task| task.selection.take())
                .is_some()
    }

    fn reserve_id(&self) -> u64 {
        allocate_telemetry_id().get()
    }

    fn current_id(&self, _task: usize) -> Option<u64> {
        None
    }

    fn current_context(&self, task: usize) -> TraceContext {
        let state = self.lock();
        context::export(state.tasks.get(&task).map_or(&self.root, Task::context))
    }

    fn settings(&self, task: usize) -> Option<TraceSelection> {
        self.lock()
            .tasks
            .get(&task)?
            .frames
            .last()?
            .selection
            .clone()
    }

    fn manual_has_recorded_id(&self) -> bool {
        false
    }

    fn manual_closed(&self, span: u64) -> bool {
        !self.lock().spans.contains_key(&span)
    }

    fn manual_activate(&self, task: usize, span: u64) -> bool {
        let mut state = self.lock();
        let Some(context) = state.spans.get(&span).cloned() else {
            return false;
        };
        let Some(frame) = state
            .tasks
            .get_mut(&task)
            .and_then(|task| task.frames.last_mut())
        else {
            return false;
        };
        frame.context = context;
        true
    }

    unsafe fn manual_start(
        &self,
        task: usize,
        _name: &str,
        _inputs: Value,
        parent: Option<u64>,
        options: &TraceSelection,
    ) -> Option<u64> {
        self.active.store(true, Ordering::Release);
        let mut state = self.lock();
        let inherited = match parent {
            Some(parent) => state.spans.get(&parent)?,
            None => state.tasks.get(&task).map_or(&self.root, Task::context),
        };
        let context = context::apply(inherited, &options.context);
        let id = self.reserve_id();
        state.spans.insert(id, context);
        Some(id)
    }

    unsafe fn manual_finish(&self, span: u64, _outcome: Option<TraceOutcome>, _value: Value) {
        self.lock().spans.remove(&span);
    }

    fn spawn(&self, parent: usize, child: usize) {
        if self.active.load(Ordering::Acquire) {
            let mut state = self.lock();
            let inherited = state
                .tasks
                .get(&parent)
                .map_or(&self.root, Task::context)
                .clone();
            state.tasks.insert(
                child,
                Task {
                    inherited,
                    ..Default::default()
                },
            );
        }
    }

    fn complete(&self, task: usize, _outcome: TraceOutcome) {
        if self.active.load(Ordering::Acquire) {
            self.lock().tasks.remove(&task);
        }
    }
}
