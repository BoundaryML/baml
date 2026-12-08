//! What the library needs from the runtime: start it, run a call (on the
//! runtime's workers, or inline on the calling thread), cancel a call, let a
//! host function wait for its reply, stop.
//!
//! The rest of the library talks to the runtime only through [`Engine`], [`CallBody`],
//! [`Outcome`], [`Cx`], [`CallCtl`] and [`ReplyWaker`]. It uses public API of
//! `bex2_abi` / `bex2_scheduler` only, and changes nothing inside them:
//!
//! - **Async calls** run in tasks spawned by one long-lived *pump* task. The
//!   pump is the root task of `Scheduler::run_rust_root_task`, driven by a
//!   library thread (worker slot 0); it drains a queue host threads fill,
//!   spawns each call with `task_spawn_simple` as a closure made by
//!   `alloc_rust_task_closure`, and parks with `task_io_wait` when the queue
//!   is empty (`SchedulerWakeGate::wake_task_from_io` wakes it).
//! - Each **call task** runs [`call_entry`]: it decodes the arguments, calls
//!   the compiled trampoline with `call_trampoline_in_task` (which may park
//!   and move between workers), and hands the outcome to [`CallBody::finish`]
//!   on whatever worker it ended on. No scheduler hook is involved: the
//!   completion is plain code after the call returns.
//! - **Sync calls** of functions that cannot wait run inline on the calling
//!   thread through a pooled *guest* `OSWorker` (a registered mutator kept
//!   IDLE between calls), on a stack the guest owns. At most [`MAX_GUESTS`]
//!   guests exist; a sync call that finds none free goes through the pump.
//!   Functions that may wait go through the pump and the host thread blocks.
//! - **Host functions** wait with `task_io_wait`; the reply thread wakes the
//!   task with [`ReplyWaker::wake`].
//! - **Cancel and deadlines** cancel the call task's cancel node
//!   (`CancelNode::cancel_subtree` with the generation the task had when the
//!   call started, so a finished task is left alone), which reaches every
//!   task the call spawned too; cancel tokens the host passes with the call
//!   are attached to the same node. [`CallCtl`] records the first cause.
//!   Cancellation acts only where code parks: a call that computes past it
//!   runs to its end.
//! - A **Rust panic** in our own code inside a call body (decoding, encoding,
//!   delivery) is caught in [`run_call`] and ends that one call as a refusal;
//!   it never unwinds into the scheduler.
//!
//! Task switching exists on aarch64 and x86-64 System V. On other targets
//! there is no pump: every call runs inline on the calling thread, and the
//! library refuses a function that may wait before it gets here.

use std::{
    collections::{HashMap, VecDeque},
    ffi::c_void,
    panic::{AssertUnwindSafe, catch_unwind},
    ptr,
    sync::{
        Arc, Condvar, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicU64, AtomicUsize, Ordering},
    },
    thread::JoinHandle,
};

use baml_native_rt::{__glue as glue, BamlCtx};
use bex2_abi::{OSWorker, ProgramInitFn, Runtime, TrampolineFn, UnwindTable, value_layout};
use bex2_heap::StackMaps;
use bex2_heap_types::{ClosureObject, ObjectLayout, Value};
use bex2_scheduler::{
    BexTask, BexTaskStack, CancelNode, CancelTokenInner, Scheduler, SchedulerWakeGate,
    alloc_rust_task_closure, call_trampoline_in_task, task_io_wait, task_spawn_simple,
};

use crate::deadline::DeadlineKey;

#[cfg(target_arch = "x86_64")]
#[path = "stack_switch.rs"]
pub(crate) mod stack_switch_x86;
#[cfg(target_arch = "x86_64")]
pub(crate) use stack_switch_x86 as stack_switch;

#[cfg(target_arch = "aarch64")]
pub(crate) use crate::stack_switch;

/// Whether the runtime switches tasks on this target (the scheduler's park,
/// spawn and call-in-task bridges exist): aarch64, and x86-64 System V.
pub(crate) const TASK_SWITCHING: bool = cfg!(any(
    target_arch = "aarch64",
    all(target_arch = "x86_64", not(windows))
));

/// The program's linker symbols the engine starts from.
#[derive(Clone, Copy)]
pub struct ProgramTables {
    pub stack_maps: *const usize,
    pub unwind_table: *const UnwindTable,
    pub init: ProgramInitFn,
    pub global_count: usize,
}

// SAFETY: static linker tables.
unsafe impl Send for ProgramTables {}

/// A worker the current code runs on. Valid only until the code parks or
/// returns; after a park, use the worker the park returned.
pub struct Cx {
    pub worker: *mut OSWorker,
}

impl Cx {
    /// The `baml_native_rt` context for this worker.
    pub fn ctx(&self) -> *mut BamlCtx {
        self.worker.cast()
    }

    pub fn worker(&mut self) -> &mut OSWorker {
        // SAFETY: a `Cx` is only made for the live worker running this code.
        unsafe { &mut *self.worker }
    }
}

/// How a call ended, as the engine saw it.
pub enum Outcome {
    /// The function returned this value (valid until the next allocation).
    Returned(Value),
    /// The function threw (or raised a panic, `Value::is_panic`). `cancelled`
    /// is true when it is the scheduler's cancellation exception.
    Threw { value: Value, cancelled: bool },
    /// The arguments were refused, or the library failed before the function
    /// ran; the function never ran.
    Refused(String),
    /// Cancelled before the function started.
    CancelledBeforeStart,
}

/// One call, as the library hands it to the engine. The engine calls
/// `decode` then `finish` (or only `finish`), on a worker, never parking in
/// between.
pub trait CallBody: Send {
    /// The function to run.
    fn trampoline(&self) -> TrampolineFn;

    /// Decodes the arguments into `args` (one slot per parameter,
    /// `Value::OMITTED` for an omitted one). May allocate, so it keeps every
    /// value it made rooted until the last allocation; the values it leaves
    /// in `args` are unrooted, and the engine hands them to the trampoline
    /// with no allocation or safepoint in between.
    fn decode(&mut self, cx: &mut Cx, args: &mut Vec<Value>) -> Result<(), String>;

    /// The type arguments to pass to the trampoline (type objects; a call of
    /// a function derived from a generic one), taken right after `decode`
    /// succeeded. Unrooted, like the arguments: `decode` makes them before
    /// its last allocation is over and nothing allocates until the call.
    fn type_args(&mut self) -> Vec<Value> {
        Vec::new()
    }

    /// Reports the end of the call. Runs on the worker the call ended on;
    /// must not park. If it panics, the body is dropped while unwinding: its
    /// `Drop` must then report the call as failed.
    fn finish(self: Box<Self>, cx: &mut Cx, outcome: Outcome);

    /// The control block cancel and deadline use.
    fn ctl(&self) -> &Arc<CallCtl>;
}

/// No cause fired.
pub const CAUSE_NONE: u32 = 0;
/// The host cancelled the call (`baml_lib_cancel`).
pub const CAUSE_CANCELLED: u32 = 1;
/// The call's deadline passed.
pub const CAUSE_TIMED_OUT: u32 = 2;
/// The library refused a host function's reply (`hostfn`): the call
/// ends with the refusal however its code went on.
pub const CAUSE_REFUSED: u32 = 3;

/// Why a call was refused (`CAUSE_REFUSED`).
#[derive(Clone, Default, Debug)]
pub struct Refusal {
    pub message: String,
    /// A host reply broke the function type (a contract violation): the call
    /// ends Panicked with `baml.panics.HostContractViolation`, not Refused.
    pub violation: bool,
    /// The host exception's class and language, for a host error the throws
    /// type refused.
    pub class_name: Option<String>,
    pub language: Option<String>,
}

/// Cancel state of one call, shared by the host side, the deadline timer and
/// the call task.
#[derive(Default)]
pub struct CallCtl {
    inner: Mutex<CtlState>,
    /// The first cause that fired (`CAUSE_*`).
    pub cause: AtomicU32,
    refusal: Mutex<Refusal>,
    /// The call's entry in the deadline timer, while armed.
    pub(crate) armed: Mutex<Option<DeadlineKey>>,
    /// Cancel tokens the host passed with the call (a call option): they are
    /// attached to the call task's cancel node, so any of them cancels it.
    linked: Mutex<Vec<Arc<CancelTokenInner>>>,
}

/// The task a call runs in: its slot and the generation it had when the call
/// started. Task slots never move or free while the scheduler lives, and the
/// scheduler's cancel functions check the generation, so a reference kept
/// past the task's end does nothing.
#[derive(Clone, Copy)]
struct TaskRef {
    task: *mut BexTask,
    generation: u32,
}

// SAFETY: only passed to the scheduler's generation-checked functions.
unsafe impl Send for TaskRef {}

impl TaskRef {
    fn node(self) -> *mut CancelNode {
        // SAFETY: a live slab slot (see the type's comment).
        unsafe { &raw mut (*self.task).cancel }
    }
}

#[derive(Default)]
struct CtlState {
    /// The call's task while it runs (none for an inline call).
    task: Option<TaskRef>,
    requested: bool,
    finished: bool,
}

/// Whether `subject` implements `iface` (with its arguments and
/// associated-type pins), as the runtime proves it for BAML code
/// (`reflect.Type._implements`).
///
/// # Safety
/// `worker` is this thread's live worker, on a stack it may allocate on.
pub(crate) unsafe fn type_implements(
    worker: *mut OSWorker,
    subject: baml_type::RealizedTy<bex2_heap_types::TypeHead>,
    iface: baml_type::RealizedTy<bex2_heap_types::TypeHead>,
) -> bool {
    let w = unsafe { &mut *worker };
    let mark = w.root_mark();
    let type_value = |w: &mut OSWorker, t| {
        let obj = w.alloc_type(None, t);
        // SAFETY: a fresh type object.
        unsafe {
            Value::object(
                bex2_abi::TAG_OBJ_TYPE,
                obj.cast::<bex2_heap_types::Object>(),
            )
        }
    };
    let s = type_value(w, subject);
    let s_root = w.push_root(s);
    let i = type_value(w, iface);
    let argv = [w.get_root(s_root), i];
    let mut out = Value::NULL;
    // SAFETY: two type values, as `reflect.Type._implements(self, other)` takes.
    unsafe {
        bex2_runtime::reflect::type_class::reflect_type_implements(
            worker,
            argv.as_ptr(),
            &raw mut out,
        );
    }
    w.pop_roots_to(mark);
    out.as_boolean().unwrap_or(false)
}

/// Wakes the tasks a cancel reached.
fn wake_all(engine: &Engine, wakes: Vec<(*mut BexTask, u32)>) {
    if wakes.is_empty() {
        return;
    }
    let gate = engine.scheduler.wake_gate();
    for (task, generation) in wakes {
        // SAFETY: the gate checks the scheduler and the generation.
        unsafe { gate.wake_task(task, generation) };
    }
}

impl CallCtl {
    fn state(&self) -> std::sync::MutexGuard<'_, CtlState> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Requests cancellation with `cause` (the first cause that fires is the
    /// one recorded). Returns false when the call already finished.
    pub fn cancel(&self, engine: &Engine, cause: u32) -> bool {
        let tok = {
            let mut st = self.state();
            if st.finished {
                return false;
            }
            st.requested = true;
            let _ =
                self.cause
                    .compare_exchange(CAUSE_NONE, cause, Ordering::AcqRel, Ordering::Acquire);
            st.task
        };
        if let Some(t) = tok {
            // Cancels the call's task and every task it spawned, as
            // cancelling its future would.
            let mut wakes = Vec::new();
            // SAFETY: see `TaskRef`; a finished task's node is dead or of
            // another generation, and this is a no-op.
            unsafe { CancelNode::cancel_subtree(t.node(), t.generation, &mut wakes) };
            wake_all(engine, wakes);
        }
        true
    }

    /// Ends the call as refused with `why` (through the call's token, as a
    /// cancel does), unless another cause came first. Returns false when the
    /// call already finished.
    pub fn refuse(&self, engine: &Engine, why: Refusal) -> bool {
        {
            let mut cur = self
                .refusal
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if self.cause() == CAUSE_NONE && cur.message.is_empty() {
                *cur = why;
            }
        }
        self.cancel(engine, CAUSE_REFUSED)
    }

    /// Why the call was refused (`CAUSE_REFUSED`).
    pub fn refusal(&self) -> Refusal {
        self.refusal
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// The first cause that fired.
    pub fn cause(&self) -> u32 {
        self.cause.load(Ordering::Acquire)
    }

    /// The cause that ended (or will end) the call: the recorded one, or
    /// cancelled when a cancel token passed with the call fired (it cancels
    /// the call's task directly, without going through `cancel`).
    pub fn effective_cause(&self) -> u32 {
        match self.cause() {
            CAUSE_NONE
                if self
                    .linked
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .iter()
                    .any(|t| t.is_cancelled()) =>
            {
                CAUSE_CANCELLED
            }
            c => c,
        }
    }

    /// Ties the call to cancel tokens the host passed with it: each is
    /// attached to the call task's cancel node, as `spawn` with a token does
    /// (one direction: cancelling the call never cancels them, and the task's
    /// end detaches them). Returns false when one has already fired: the call
    /// is then cancelled before it runs (cause recorded). Called from the
    /// call's own task once it has started (`start` stored it). An inline
    /// call has no task and cannot wait: the tokens only decide its status.
    pub fn link_tokens(&self, engine: &Engine, tokens: Vec<Arc<CancelTokenInner>>) -> bool {
        if tokens.iter().any(|t| t.is_cancelled()) {
            self.cancel(engine, CAUSE_CANCELLED);
            return false;
        }
        let own = self.state().task;
        if let Some(t) = own {
            let mut wakes = Vec::new();
            for tok in &tokens {
                // A token that fires meanwhile cancels the node here; the
                // task is this one, running now, and sees it where it next
                // waits.
                // SAFETY: our own running task's node and generation.
                let _ = unsafe {
                    CancelNode::attach_ext_token(t.node(), t.generation, tok, &mut wakes)
                };
            }
            wake_all(engine, wakes);
        }
        *self
            .linked
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = tokens;
        true
    }

    /// Whether the call's body has finished (cancels no longer reach it).
    pub fn is_finished(&self) -> bool {
        self.state().finished
    }

    /// Called by the call when it starts, with its task (none for an inline
    /// call). Returns false if a cancel arrived first.
    fn start(&self, task: Option<TaskRef>) -> bool {
        let mut st = self.state();
        st.task = task;
        !st.requested
    }

    fn finish(&self) {
        let mut st = self.state();
        st.finished = true;
        st.task = None;
    }
}

/// Wakes a task parked in [`wait_for_reply`] from any thread.
pub struct ReplyWaker {
    gate: Arc<SchedulerWakeGate>,
    task: *mut BexTask,
    generation: u32,
}

// SAFETY: the gate checks the generation; the pointer is never dereferenced
// once the slot was reused.
unsafe impl Send for ReplyWaker {}
unsafe impl Sync for ReplyWaker {}

impl ReplyWaker {
    pub fn wake(&self) {
        // SAFETY: `wake_task_from_io` checks the generation and the gate.
        unsafe { self.gate.wake_task_from_io(self.task, self.generation) };
    }
}

/// A waker for the task running on `cx`, or `None` outside a task (an
/// inline sync call, which cannot wait).
pub fn reply_waker(cx: &mut Cx) -> Option<ReplyWaker> {
    let w = cx.worker();
    let task = w.ext.current_task.cast::<BexTask>();
    if task.is_null() {
        return None;
    }
    let gate = Scheduler::from_worker(w)?.wake_gate();
    // SAFETY: the running task's slot is live.
    let generation = unsafe { (*task).generation(Ordering::Acquire) };
    Some(ReplyWaker {
        gate,
        task,
        generation,
    })
}

/// The wait ended because the task was cancelled (the cancellation
/// exception is pending on the live worker).
#[derive(Debug)]
pub struct Cancelled;

/// Parks the current task until `ready()` holds (re-checked after every
/// wake). Returns the live worker, or `Err` with it when the task was
/// cancelled while waiting (the cancellation exception is pending on it).
pub fn wait_for_reply(cx: &mut Cx, ready: &dyn Fn() -> bool) -> Result<(), Cancelled> {
    let task = cx.worker().ext.current_task.cast::<BexTask>();
    if task.is_null() {
        return Err(Cancelled);
    }
    loop {
        // SAFETY: our own task.
        unsafe { (*task).io_notified.store(false, Ordering::SeqCst) };
        if ready() {
            return Ok(());
        }
        // SAFETY: inside a task, on its worker.
        cx.worker = unsafe { task_io_wait(cx.worker, 0, 0) };
        if cx.worker().has_exception() {
            return Err(Cancelled);
        }
    }
}

/// The pump: the queue host threads fill and the task that drains it.
struct Pump {
    queue: Mutex<VecDeque<u64>>,
    bodies: Mutex<HashMap<u64, Box<dyn CallBody>>>,
    next: AtomicU64,
    task: AtomicPtr<BexTask>,
    generation: AtomicU32,
    gate: OnceLock<Arc<SchedulerWakeGate>>,
    stop: AtomicBool,
    started: (Mutex<bool>, Condvar),
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Pump {
    fn wake(&self) {
        if let Some(gate) = self.gate.get() {
            let task = self.task.load(Ordering::Acquire);
            // SAFETY: the gate checks the generation.
            unsafe { gate.wake_task_from_io(task, self.generation.load(Ordering::Acquire)) };
        }
    }
}

struct Guest {
    worker: Box<OSWorker>,
    stack: BexTaskStack,
}

// SAFETY: a guest is used by one thread at a time (taken from the pool).
unsafe impl Send for Guest {}

const GUEST_STACK: usize = 4 * 1024 * 1024;
/// Most guest workers the engine keeps registered. Each registered worker
/// adds a mutator every collection stops; beyond this, sync calls go through
/// the pump (on targets with task switching).
pub const MAX_GUESTS: usize = 16;

/// The running runtime.
pub struct Engine {
    runtime: Arc<Runtime>,
    scheduler: Arc<Scheduler>,
    pump: Arc<Pump>,
    main: Mutex<Option<JoinHandle<()>>>,
    guests: Mutex<Vec<Guest>>,
    /// Guest workers registered now (pooled or in use).
    guest_count: AtomicUsize,
}

// SAFETY: every field is thread-safe or behind a lock.
unsafe impl Send for Engine {}
unsafe impl Sync for Engine {}

impl Engine {
    /// Creates the runtime, runs program init, and starts the workers.
    /// `workers` = 0 means the scheduler's default (`BAML_WORKERS` or one per
    /// core).
    pub fn start(tables: ProgramTables, workers: usize) -> Result<Arc<Self>, String> {
        let (tx, rx) = std::sync::mpsc::channel::<Result<Arc<Self>, String>>();
        let handle = std::thread::Builder::new()
            .name("baml-lib-main".to_string())
            .stack_size(MAIN_STACK)
            .spawn(move || main_thread(tables, workers, &tx))
            .map_err(|e| format!("cannot start the library thread: {e}"))?;
        match rx.recv() {
            Ok(Ok(engine)) => {
                *lock(&engine.main) = Some(handle);
                Ok(engine)
            }
            Ok(Err(e)) => {
                let _ = handle.join();
                Err(e)
            }
            Err(_) => {
                let _ = handle.join();
                Err("the library thread stopped during init".to_string())
            }
        }
    }

    pub fn scheduler(&self) -> &Arc<Scheduler> {
        &self.scheduler
    }

    pub fn runtime(&self) -> &Arc<Runtime> {
        &self.runtime
    }

    /// Guest workers registered now (`baml_lib_stats` "guests").
    pub fn guests(&self) -> usize {
        self.guest_count.load(Ordering::Relaxed)
    }

    /// Whether calls can wait (park) on this target.
    pub const fn can_wait() -> bool {
        TASK_SWITCHING
    }

    /// Starts a call on the runtime's workers. Returns at once (on targets
    /// without task switching it runs the call on this thread first).
    pub fn submit(&self, body: Box<dyn CallBody>) {
        if !Self::can_wait() {
            // No task switching: run it on this thread (the library refused
            // every function that may wait).
            let _ = self.run_inline(body);
            return;
        }
        let id = self.pump.next.fetch_add(1, Ordering::Relaxed);
        lock(&self.pump.bodies).insert(id, body);
        lock(&self.pump.queue).push_back(id);
        self.pump.wake();
    }

    /// Runs a call of a function that cannot wait on the calling thread,
    /// through a guest worker, and returns when `finish` has run. Gives the
    /// body back when no guest is free and [`MAX_GUESTS`] are registered
    /// (only where calls can wait: elsewhere a temporary guest runs it).
    pub fn run_inline(&self, body: Box<dyn CallBody>) -> Result<(), Box<dyn CallBody>> {
        let mut body = Some(body);
        let _ = self.on_guest(|worker| {
            if let Some(b) = body.take() {
                run_call(worker, b, false);
            }
        });
        // Still here: no guest was free (the closure never ran).
        body.map_or(Ok(()), Err)
    }

    /// Runs `f` on a guest worker, on the guest's stack, from this thread.
    /// `None` when no guest is free and [`MAX_GUESTS`] are registered (only
    /// where calls can wait: elsewhere a temporary guest runs it), or when
    /// `f` panicked.
    pub fn on_guest<R>(&self, f: impl FnOnce(*mut OSWorker) -> R) -> Option<R> {
        let pooled = lock(&self.guests).pop();
        let mut guest = match pooled {
            Some(g) => g,
            None => {
                let n = self.guest_count.fetch_add(1, Ordering::Relaxed);
                if n >= MAX_GUESTS && Self::can_wait() {
                    self.guest_count.fetch_sub(1, Ordering::Relaxed);
                    return None;
                }
                let mut worker = OSWorker::new(Arc::clone(&self.runtime));
                // A new worker starts RUNNING; a pooled guest must be IDLE.
                worker.enter_idle();
                Guest {
                    worker,
                    stack: BexTaskStack::allocate(GUEST_STACK),
                }
            }
        };
        guest.worker.exit_idle();
        let worker: *mut OSWorker = &raw mut *guest.worker;
        let limit = guest.stack.stack_limit();
        let top = guest.stack.stack_hi();
        let mut f = Some(f);
        let mut out = None;
        let mut run = || {
            // SAFETY: this thread owns the guest worker until it goes back to the pool.
            unsafe { (*worker).set_task_stack_limit(limit) };
            if let Some(f) = f.take() {
                out = Some(f(worker));
            }
            unsafe { (*worker).set_task_stack_limit(ptr::null_mut()) };
        };
        #[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
        // SAFETY: the guest's stack is used by this thread only.
        let ok = unsafe { stack_switch::run_on_stack(top, &mut run) };
        #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
        let ok = {
            let _ = top;
            catch_unwind(AssertUnwindSafe(&mut run)).is_ok()
        };
        guest.worker.enter_idle();
        let mut pool = lock(&self.guests);
        if ok && pool.len() < MAX_GUESTS {
            pool.push(guest);
        } else {
            // A guest whose call panicked outside the body's own catch has an
            // unknown state, and a temporary one beyond the cap is not kept.
            drop(pool);
            self.guest_count.fetch_sub(1, Ordering::Relaxed);
            drop(guest);
        }
        out
    }

    /// Stops the pump and the workers and frees the runtime. A task that is
    /// computing runs until it parks or ends first; calls still waiting are
    /// abandoned (their `finish` never runs), and bodies never started are
    /// dropped.
    pub fn shutdown(&self) {
        self.pump.stop.store(true, Ordering::SeqCst);
        self.pump.wake();
        if let Some(h) = lock(&self.main).take() {
            let _ = h.join();
        }
        let guests = std::mem::take(&mut *lock(&self.guests));
        self.guest_count.fetch_sub(guests.len(), Ordering::Relaxed);
        drop(guests);
        let bodies: Vec<Box<dyn CallBody>> =
            lock(&self.pump.bodies).drain().map(|(_, b)| b).collect();
        lock(&self.pump.queue).clear();
        drop(bodies);
    }
}

/// Stack of the library's main thread (worker slot 0; program init runs on
/// it where calls cannot switch tasks).
const MAIN_STACK: usize = 16 * 1024 * 1024;

fn main_thread(
    tables: ProgramTables,
    workers: usize,
    tx: &std::sync::mpsc::Sender<Result<Arc<Engine>, String>>,
) {
    // SAFETY: the linker tables of this program.
    let maps = unsafe { StackMaps::decode(tables.stack_maps) };
    let runtime = Runtime::new(tables.global_count, maps, tables.unwind_table);
    let mut w0 = OSWorker::new(Arc::clone(&runtime));
    let scheduler = if workers == 0 {
        Scheduler::new(Arc::clone(&runtime))
    } else {
        Scheduler::with_worker_count(Arc::clone(&runtime), workers)
    };
    // Where calls cannot switch tasks, init runs on this thread's own stack:
    // give it a limit, so a too-deep initializer fails with StackOverflow
    // instead of crashing the process (where tasks switch, it runs as a task).
    if !Engine::can_wait() {
        /// Below the first frame of the thread: the part of its stack above
        /// this frame, and the guard page, are well within this.
        const SLACK: usize = 256 * 1024;
        let here = 0u8;
        let top = std::ptr::addr_of!(here) as usize;
        let limit = top - MAIN_STACK + SLACK + bex2_scheduler::RUNTIME_STACK_RESERVE;
        w0.set_task_stack_limit(limit as *mut u8);
    }
    // SAFETY: w0 is this thread's worker.
    unsafe { scheduler.run_program_init_once(&mut w0, tables.init) };
    if !Engine::can_wait() {
        w0.set_task_stack_limit(ptr::null_mut());
    }
    if let Some((exc, _ctx)) = w0.take_exception() {
        // SAFETY: `exc` is live until the next allocation.
        let msg = unsafe { bex2_runtime::ops::format_value_to_string(&mut w0, exc) }
            .unwrap_or_else(|| "<unprintable exception>".to_string());
        scheduler.detach();
        let _ = tx.send(Err(format!("program initialization failed: {msg}")));
        return;
    }
    let pump = Arc::new(Pump {
        queue: Mutex::new(VecDeque::new()),
        bodies: Mutex::new(HashMap::new()),
        next: AtomicU64::new(1),
        task: AtomicPtr::new(ptr::null_mut()),
        generation: AtomicU32::new(0),
        gate: OnceLock::new(),
        stop: AtomicBool::new(false),
        started: (Mutex::new(false), Condvar::new()),
    });
    let engine = Arc::new(Engine {
        runtime: Arc::clone(&runtime),
        scheduler: Arc::clone(&scheduler),
        pump: Arc::clone(&pump),
        main: Mutex::new(None),
        guests: Mutex::new(Vec::new()),
        guest_count: AtomicUsize::new(0),
    });
    if !Engine::can_wait() {
        // No pump: calls run inline (see `Engine::submit`). This thread's
        // worker runs nothing from here on: it must be IDLE, or every
        // stop-the-world collection a guest starts waits for it for ever.
        w0.enter_idle();
        let _ = tx.send(Ok(engine));
        let (lock_, cv) = &pump.started;
        let mut g = lock(lock_);
        while !pump.stop.load(Ordering::SeqCst) {
            g = cv
                .wait_timeout(g, std::time::Duration::from_millis(50))
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0;
        }
        drop(g);
        w0.exit_idle();
        scheduler.detach();
        return;
    }
    // Tell `init` we are up once the pump runs.
    let tx2 = tx.clone();
    let engine2 = Arc::clone(&engine);
    let notifier = std::thread::spawn(move || {
        let (lock_, cv) = &engine2.pump.started;
        let mut started = lock(lock_);
        while !*started {
            started = cv
                .wait(started)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        let _ = tx2.send(Ok(Arc::clone(&engine2)));
    });
    drop(engine);
    let args = Arc::as_ptr(&pump).cast::<Value>();
    // SAFETY: w0 is this thread's worker; `pump` outlives the root task.
    let _ = unsafe { scheduler.run_rust_root_task(&mut w0, pump_entry, args, 0) };
    let _ = notifier.join();
    scheduler.detach();
}

/// The pump task's body (a `RustTaskTrampolineFn`).
unsafe extern "C" fn pump_entry(
    worker: *mut OSWorker,
    args: *const Value,
    _argc: usize,
    _out: *mut Value,
) -> *mut OSWorker {
    // SAFETY: `args` is the `Pump` passed by `main_thread`.
    let pump = unsafe { &*args.cast::<Pump>() };
    let mut w = worker;
    let task = unsafe { (&*w).ext.current_task.cast::<BexTask>() };
    let generation = unsafe { (*task).generation(Ordering::Acquire) };
    pump.generation.store(generation, Ordering::Release);
    pump.task.store(task, Ordering::Release);
    if let Some(s) = Scheduler::from_worker(unsafe { &*w }) {
        let _ = pump.gate.set(s.wake_gate());
    }
    {
        let (lock_, cv) = &pump.started;
        *lock(lock_) = true;
        cv.notify_all();
    }
    let pump_addr = Value::int(args as usize as i64);
    loop {
        unsafe { (*task).io_notified.store(false, Ordering::SeqCst) };
        if pump.stop.load(Ordering::SeqCst) {
            break;
        }
        loop {
            let next = lock(&pump.queue).pop_front();
            let Some(id) = next else { break };
            // SAFETY: on our task's live worker; nothing allocates between
            // making the closure and spawning it.
            let clo = alloc_rust_task_closure(
                unsafe { &mut *w },
                call_entry,
                &[pump_addr, Value::int(id as i64)],
            );
            let (w2, _future) = unsafe { task_spawn_simple(w, clo) };
            w = w2;
        }
        if lock(&pump.queue).is_empty() && !pump.stop.load(Ordering::SeqCst) {
            w = unsafe { task_io_wait(w, 0, 0) };
            let _ = unsafe { (*w).take_exception() };
        }
    }
    w
}

/// Reads int capture `i` (after the trampoline address) of a closure made by
/// `alloc_rust_task_closure`.
pub(crate) fn closure_capture_int(closure: Value, i: usize) -> Option<i64> {
    // SAFETY: layout checked first; a closure's captures are immutable cells.
    unsafe {
        if value_layout(closure) != Some(ObjectLayout::Closure) {
            return None;
        }
        let obj = closure.as_ptr()?;
        let clo = obj.cast::<ClosureObject>().as_ref();
        let caps = clo.captures();
        let cell = caps.get(i + 1)?.cell;
        cell.as_ref().value.get_relaxed().as_int()
    }
}

/// The body of a call task (a `RustTaskTrampolineFn`).
unsafe extern "C" fn call_entry(
    worker: *mut OSWorker,
    args: *const Value,
    argc: usize,
    _out: *mut Value,
) -> *mut OSWorker {
    if argc == 0 {
        return worker;
    }
    let closure = unsafe { *args };
    let (Some(pump_addr), Some(id)) = (
        closure_capture_int(closure, 0),
        closure_capture_int(closure, 1),
    ) else {
        return worker;
    };
    // SAFETY: the pump outlives every call task (shutdown joins the pump's thread).
    let pump = unsafe { &*(pump_addr as usize as *const Pump) };
    let Some(body) = lock(&pump.bodies).remove(&(id as u64)) else {
        return worker;
    };
    run_call(worker, body, true)
}

/// Decodes, runs and finishes one call on `worker`. `in_task`: the call
/// runs in a task (it may park); otherwise on a guest worker.
///
/// A Rust panic in `decode` or `finish` (a bug in the library) is caught
/// here: the roots it left are popped and the call ends as a refusal (for
/// `finish`, by the body's `Drop` as it unwinds). Nothing unwinds into the
/// scheduler or the compiled code.
fn run_call(worker: *mut OSWorker, body: Box<dyn CallBody>, in_task: bool) -> *mut OSWorker {
    let mut cx = Cx { worker };
    let ctl = Arc::clone(body.ctl());
    let task = if in_task {
        let task = cx.worker().ext.current_task.cast::<BexTask>();
        // SAFETY: our own running task.
        (!task.is_null()).then(|| TaskRef {
            task,
            generation: unsafe { (*task).generation(Ordering::Acquire) },
        })
    } else {
        None
    };
    crate::library::debug_delay(crate::library::DebugPoint::Start);
    if !ctl.start(task) {
        ctl.finish();
        finish_guarded(&mut cx, body, Outcome::CancelledBeforeStart);
        return cx.worker;
    }
    let mut body = body;
    let mut args: Vec<Value> = Vec::new();
    let mark = glue::root_mark(cx.ctx());
    let decoded = catch_unwind(AssertUnwindSafe(|| body.decode(&mut cx, &mut args)));
    let refused = match decoded {
        Ok(Ok(())) => None,
        Ok(Err(why)) => Some(why),
        Err(panic) => {
            glue::pop_roots_to(cx.ctx(), mark);
            let _ = cx.worker().take_exception();
            Some(format!(
                "the library failed while decoding the arguments: {}",
                panic_message(&panic)
            ))
        }
    };
    if let Some(why) = refused {
        ctl.finish();
        finish_guarded(&mut cx, body, Outcome::Refused(why));
        return cx.worker;
    }
    let tramp = body.trampoline();
    let type_args = body.type_args();
    let mut out = Value::NULL;
    if in_task && type_args.is_empty() {
        // SAFETY: inside a task on its worker; `args` were produced by
        // `decode` with no allocation since.
        cx.worker = unsafe {
            call_trampoline_in_task(cx.worker, tramp, args.as_ptr(), args.len(), &raw mut out)
        };
    } else if in_task {
        // SAFETY: as above; the type objects too.
        cx.worker = unsafe {
            call_typed_trampoline_in_task(cx.worker, tramp, &args, &type_args, &raw mut out)
        };
    } else {
        // SAFETY: a registered RUNNING guest worker on a library stack.
        unsafe {
            tramp(
                cx.worker.cast::<c_void>(),
                args.as_ptr(),
                args.len(),
                &raw mut out,
                if type_args.is_empty() {
                    ptr::null()
                } else {
                    type_args.as_ptr()
                },
                type_args.len(),
            );
        }
    }
    drop(args);
    drop(type_args);
    let outcome = match cx.worker().take_exception() {
        Some((value, _ctx)) => {
            let cancelled = Scheduler::from_worker(cx.worker())
                .is_some_and(|s| s.is_cancelled_exception(value));
            Outcome::Threw { value, cancelled }
        }
        None => Outcome::Returned(out),
    };
    ctl.finish();
    finish_guarded(&mut cx, body, outcome);
    cx.worker
}

/// `call_trampoline_in_task` with type arguments (the scheduler's bridge
/// passes none): calls `tramp` with the worker in the pinned register, as
/// `bex2_scheduler`'s `bridge_call_trampoline` does, and returns the live
/// worker (the task may have moved while the call parked).
///
/// # Safety
/// Inside a task, on its worker; `args` and `type_args` are values with no
/// allocation since they were made.
unsafe fn call_typed_trampoline_in_task(
    worker: *mut OSWorker,
    tramp: TrampolineFn,
    args: &[Value],
    type_args: &[Value],
    out: *mut Value,
) -> *mut OSWorker {
    // SAFETY: our own running task.
    let task = unsafe { (&*worker).ext.current_task.cast::<BexTask>() };
    #[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
    // SAFETY: forwarded contract.
    let post = unsafe {
        typed_bridge::bridge(
            worker,
            tramp,
            args.as_ptr(),
            args.len(),
            out,
            type_args.as_ptr(),
            type_args.len(),
        )
    };
    #[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
    let post = {
        // SAFETY: forwarded contract.
        unsafe {
            tramp(
                worker.cast::<c_void>(),
                args.as_ptr(),
                args.len(),
                out,
                type_args.as_ptr(),
                type_args.len(),
            );
        }
        worker
    };
    // The live worker, as the scheduler's `reload_live_worker` reads it.
    if !task.is_null() {
        // SAFETY: our own task slot.
        let cur = unsafe { (*task).current_worker.cast::<OSWorker>() };
        if !cur.is_null() {
            return cur;
        }
    }
    post
}

#[cfg(target_arch = "aarch64")]
mod typed_bridge {
    use bex2_abi::{OSWorker, TrampolineFn};
    use bex2_heap_types::Value;

    /// `x0` worker, `x1` trampoline, `x2` args, `x3` argc, `x4` out, `x5`
    /// type args, `x6` their count. Sets `x21` (the pinned worker register)
    /// to the worker, calls `x1(x0, x2, x3, x4, x5, x6)` and returns `x21`,
    /// which compiled code leaves holding the live worker.
    #[unsafe(naked)]
    pub(super) unsafe extern "C" fn bridge(
        _worker: *mut OSWorker,
        _trampoline: TrampolineFn,
        _args: *const Value,
        _argc: usize,
        _out: *mut Value,
        _type_args: *const Value,
        _ntypeargs: usize,
    ) -> *mut OSWorker {
        core::arch::naked_asm!(
            "sub sp, sp, #32",
            "stp x29, x30, [sp, #0]",
            "stp x19, x21, [sp, #16]",
            "mov x29, sp",
            "mov x19, x1",
            "mov x21, x0",
            "mov x1, x2",
            "mov x2, x3",
            "mov x3, x4",
            "mov x4, x5",
            "mov x5, x6",
            "blr x19",
            "mov x0, x21",
            "ldp x19, x21, [sp, #16]",
            "ldp x29, x30, [sp, #0]",
            "add sp, sp, #32",
            "ret",
        );
    }
}

#[cfg(all(target_arch = "x86_64", not(windows)))]
mod typed_bridge {
    use bex2_abi::{OSWorker, TrampolineFn};
    use bex2_heap_types::Value;

    /// System V: `rdi` worker, `rsi` trampoline, `rdx` args, `rcx` argc,
    /// `r8` out, `r9` type args, their count on the stack. Sets `r15` (the
    /// pinned worker register) to the worker, calls
    /// `rsi(rdi, rdx, rcx, r8, r9, count)` and returns `r15`, which compiled
    /// code leaves holding the live worker.
    #[unsafe(naked)]
    pub(super) unsafe extern "C" fn bridge(
        _worker: *mut OSWorker,
        _trampoline: TrampolineFn,
        _args: *const Value,
        _argc: usize,
        _out: *mut Value,
        _type_args: *const Value,
        _ntypeargs: usize,
    ) -> *mut OSWorker {
        core::arch::naked_asm!(
            "push rbp",
            "mov rbp, rsp",
            // Callee-saved registers this bridge uses; the stack stays
            // 16-byte aligned at the call.
            "push rbx",
            "push r15",
            "mov rbx, rsi",
            "mov r15, rdi",
            "mov rsi, rdx",
            "mov rdx, rcx",
            "mov rcx, r8",
            "mov r8, r9",
            "mov r9, [rbp + 16]",
            "call rbx",
            "mov rax, r15",
            "pop r15",
            "pop rbx",
            "pop rbp",
            "ret",
        );
    }
}

/// `body.finish(outcome)`, with a Rust panic caught: the body was moved into
/// the call, so it drops while unwinding and reports the call as failed.
fn finish_guarded(cx: &mut Cx, body: Box<dyn CallBody>, outcome: Outcome) {
    let mark = glue::root_mark(cx.ctx());
    let r = catch_unwind(AssertUnwindSafe(|| body.finish(cx, outcome)));
    if r.is_err() {
        glue::pop_roots_to(cx.ctx(), mark);
        let _ = cx.worker().take_exception();
    }
}

/// The message of a caught panic, for a refusal.
pub fn panic_message(panic: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = panic.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = panic.downcast_ref::<String>() {
        s.clone()
    } else {
        "a Rust panic".to_string()
    }
}
