//! What the library needs from the runtime: start it, run a call (on the
//! runtime's workers, or inline on the calling thread), cancel a call, let a
//! host function wait for its reply, stop.
//!
//! **Seam (frozen for phase 1).** Track B owns this file. The rest of the
//! library talks to the runtime only through [`Engine`], [`CallBody`],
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
//!   IDLE between calls), on a stack the guest owns. Functions that may
//!   wait go through the pump and the host thread blocks.
//! - **Host functions** wait with `task_io_wait`; the reply thread wakes the
//!   task with [`ReplyWaker::wake`].
//! - **Cancel** fires the call task's own cancel token (each spawned task has
//!   one, linked to the pump's).
//!
//! Task switching is aarch64-only in this base: on other targets the pump
//! cannot park, so every call runs inline and a function that waits aborts.

use std::{
    collections::{HashMap, VecDeque},
    ffi::c_void,
    ptr,
    sync::{
        Arc, Condvar, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicU64, Ordering},
    },
    thread::JoinHandle,
};

use baml_native_rt::BamlCtx;
use bex2_abi::{OSWorker, ProgramInitFn, Runtime, TrampolineFn, UnwindTable, value_layout};
use bex2_heap::StackMaps;
use bex2_heap_types::{ClosureObject, ObjectLayout, Value};
use bex2_scheduler::{
    BexTask, BexTaskStack, CancelTokenInner, Scheduler, SchedulerWakeGate, alloc_rust_task_closure,
    call_trampoline_in_task, task_io_wait, task_spawn_simple,
};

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
    /// The arguments were refused; the function never ran.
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

    /// Reports the end of the call. Runs on the worker the call ended on;
    /// must not park.
    fn finish(self: Box<Self>, cx: &mut Cx, outcome: Outcome);

    /// The control block cancel and deadline use.
    fn ctl(&self) -> &Arc<CallCtl>;
}

/// Cancel state of one call, shared by the host side and the call task.
#[derive(Default)]
pub struct CallCtl {
    inner: Mutex<CtlState>,
    /// Why the call was stopped: 0 none, 1 cancelled, 2 timed out.
    pub cause: AtomicU32,
}

#[derive(Default)]
struct CtlState {
    token: Option<Arc<CancelTokenInner>>,
    requested: bool,
    finished: bool,
}

impl CallCtl {
    /// Requests cancellation with `cause`. Returns false when the call
    /// already finished.
    pub fn cancel(&self, engine: &Engine, cause: u32) -> bool {
        let tok = {
            let mut st = self.inner.lock().unwrap();
            if st.finished {
                return false;
            }
            st.requested = true;
            let _ = self
                .cause
                .compare_exchange(0, cause, Ordering::AcqRel, Ordering::Acquire);
            st.token.clone()
        };
        if let Some(tok) = tok {
            engine.scheduler.fire_cancel_token(&tok);
        }
        true
    }

    /// Called by the call task when it starts. Returns false if a cancel
    /// arrived first.
    fn start(&self, token: Option<Arc<CancelTokenInner>>) -> bool {
        let mut st = self.inner.lock().unwrap();
        st.token = token;
        !st.requested
    }

    fn finish(&self) {
        let mut st = self.inner.lock().unwrap();
        st.finished = true;
        st.token = None;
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
const MAX_GUESTS: usize = 16;

/// The running runtime.
pub struct Engine {
    runtime: Arc<Runtime>,
    scheduler: Arc<Scheduler>,
    pump: Arc<Pump>,
    main: Mutex<Option<JoinHandle<()>>>,
    guests: Mutex<Vec<Guest>>,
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
            .stack_size(16 * 1024 * 1024)
            .spawn(move || main_thread(tables, workers, &tx))
            .map_err(|e| format!("cannot start the library thread: {e}"))?;
        match rx.recv() {
            Ok(Ok(engine)) => {
                *engine.main.lock().unwrap() = Some(handle);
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

    /// Starts a call on the runtime's workers. Returns at once.
    pub fn submit(&self, body: Box<dyn CallBody>) {
        if cfg!(not(target_arch = "aarch64")) {
            // No task switching: run it on this thread.
            self.run_inline(body);
            return;
        }
        let id = self.pump.next.fetch_add(1, Ordering::Relaxed);
        self.pump.bodies.lock().unwrap().insert(id, body);
        self.pump.queue.lock().unwrap().push_back(id);
        self.pump.wake();
    }

    /// Runs a call of a function that cannot wait on the calling thread,
    /// through a guest worker, and returns when `finish` has run.
    pub fn run_inline(&self, body: Box<dyn CallBody>) {
        let pooled = self.guests.lock().unwrap().pop();
        let mut guest = pooled.unwrap_or_else(|| {
            let mut worker = OSWorker::new(Arc::clone(&self.runtime));
            worker.enter_idle();
            Guest {
                worker,
                stack: BexTaskStack::allocate(GUEST_STACK),
            }
        });
        guest.worker.exit_idle();
        let worker: *mut OSWorker = &raw mut *guest.worker;
        let limit = guest.stack.stack_limit();
        let top = guest.stack.stack_hi();
        let mut body = Some(body);
        let mut run = || {
            // SAFETY: this thread owns the guest worker until it goes back to the pool.
            unsafe { (*worker).set_task_stack_limit(limit) };
            if let Some(b) = body.take() {
                run_call(worker, b, false);
            }
            unsafe { (*worker).set_task_stack_limit(ptr::null_mut()) };
        };
        #[cfg(target_arch = "aarch64")]
        // SAFETY: the guest's stack is used by this thread only.
        let ok = unsafe { crate::stack_switch::run_on_stack(top, &mut run) };
        #[cfg(not(target_arch = "aarch64"))]
        let ok = {
            let _ = top;
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(&mut run)).is_ok()
        };
        guest.worker.enter_idle();
        if ok {
            let mut pool = self.guests.lock().unwrap();
            if pool.len() < MAX_GUESTS {
                pool.push(guest);
            }
        }
        // A guest whose call panicked is dropped: its state is unknown.
    }

    /// Stops the pump and the workers and frees the runtime. Calls still
    /// waiting are abandoned (their `finish` never runs).
    pub fn shutdown(&self) {
        self.pump.stop.store(true, Ordering::SeqCst);
        self.pump.wake();
        if let Some(h) = self.main.lock().unwrap().take() {
            let _ = h.join();
        }
        self.guests.lock().unwrap().clear();
        self.pump.bodies.lock().unwrap().clear();
    }
}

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
    // SAFETY: w0 is this thread's worker.
    unsafe { scheduler.run_program_init_once(&mut w0, tables.init) };
    if let Some((exc, _ctx)) = w0.take_exception() {
        // SAFETY: `exc` is live until the next allocation.
        let msg = unsafe { bex2_runtime::ops::format_value_to_string(&mut w0, exc) }
            .unwrap_or_else(|| "program init threw".to_string());
        scheduler.detach();
        let _ = tx.send(Err(msg));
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
    });
    if cfg!(not(target_arch = "aarch64")) {
        // No pump: calls run inline (see `Engine::submit`).
        let _ = tx.send(Ok(engine));
        let (lock, cv) = &pump.started;
        let mut g = lock.lock().unwrap();
        while !pump.stop.load(Ordering::SeqCst) {
            g = cv
                .wait_timeout(g, std::time::Duration::from_millis(50))
                .unwrap()
                .0;
        }
        drop(g);
        scheduler.detach();
        return;
    }
    // Tell `init` we are up once the pump runs.
    let tx2 = tx.clone();
    let engine2 = Arc::clone(&engine);
    let notifier = std::thread::spawn(move || {
        let (lock, cv) = &engine2.pump.started;
        let mut started = lock.lock().unwrap();
        while !*started {
            started = cv.wait(started).unwrap();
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
        let (lock, cv) = &pump.started;
        *lock.lock().unwrap() = true;
        cv.notify_all();
    }
    let pump_addr = Value::int(args as usize as i64);
    loop {
        unsafe { (*task).io_notified.store(false, Ordering::SeqCst) };
        if pump.stop.load(Ordering::SeqCst) {
            break;
        }
        loop {
            let next = pump.queue.lock().unwrap().pop_front();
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
        if pump.queue.lock().unwrap().is_empty() && !pump.stop.load(Ordering::SeqCst) {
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
    let Some(body) = pump.bodies.lock().unwrap().remove(&(id as u64)) else {
        return worker;
    };
    run_call(worker, body, true)
}

/// Decodes, runs and finishes one call on `worker`. `in_task`: the call
/// runs in a task (it may park); otherwise on a guest worker.
fn run_call(worker: *mut OSWorker, body: Box<dyn CallBody>, in_task: bool) -> *mut OSWorker {
    let mut cx = Cx { worker };
    let ctl = Arc::clone(body.ctl());
    let token = if in_task {
        let task = cx.worker().ext.current_task.cast::<BexTask>();
        // SAFETY: our own running task.
        (!task.is_null())
            .then(|| unsafe { (*task).cancel_token.clone() })
            .flatten()
    } else {
        None
    };
    if !ctl.start(token) {
        ctl.finish();
        body.finish(&mut cx, Outcome::CancelledBeforeStart);
        return cx.worker;
    }
    let mut body = body;
    let mut args: Vec<Value> = Vec::new();
    if let Err(why) = body.decode(&mut cx, &mut args) {
        ctl.finish();
        body.finish(&mut cx, Outcome::Refused(why));
        return cx.worker;
    }
    let tramp = body.trampoline();
    let mut out = Value::NULL;
    if in_task {
        // SAFETY: inside a task on its worker; `args` were produced by
        // `decode` with no allocation since.
        cx.worker = unsafe {
            call_trampoline_in_task(cx.worker, tramp, args.as_ptr(), args.len(), &raw mut out)
        };
    } else {
        // SAFETY: a registered RUNNING guest worker on a library stack.
        unsafe {
            tramp(
                cx.worker.cast::<c_void>(),
                args.as_ptr(),
                args.len(),
                &raw mut out,
                ptr::null(),
                0,
            );
        }
    }
    drop(args);
    let outcome = match cx.worker().take_exception() {
        Some((value, _ctx)) => {
            let cancelled = Scheduler::from_worker(cx.worker())
                .is_some_and(|s| s.is_cancelled_exception(value));
            Outcome::Threw { value, cancelled }
        }
        None => Outcome::Returned(out),
    };
    ctl.finish();
    body.finish(&mut cx, outcome);
    cx.worker
}
