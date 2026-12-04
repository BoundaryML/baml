//! Library state: the runtime and its service-mode scheduler, calls in flight,
//! the event queue with its wake pipe, results kept for `take`, and the pool
//! of idle guest workers lent to host threads for `call_sync`.
//!
//! Host threads never touch BAML memory here, except inside the guest window
//! of [`Library::call_sync`] (between `exit_idle` and `enter_idle`, managed by
//! the scheduler), which runs on a stack the guest owns.

use std::{
    cell::UnsafeCell,
    collections::{HashMap, VecDeque},
    ffi::c_void,
    mem::ManuallyDrop,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicPtr, AtomicU64, AtomicUsize, Ordering},
    },
    thread::{self, Thread},
    time::Duration,
};

use bex2_heap::{OSWorker, StackMaps};
use bex2_heap_types::{
    exports::{
        CALLABLE_FLAG_CLOSURE, CALLABLE_FLAG_MAY_WAIT, EXPORT_TABLE_VERSION, ExportExt,
        ExportTable, ExportedFunc, FnSig, ProgramInitFn, TrampolineFn, UnwindTable,
    },
    object::{
        BoundMethodObject, ClosureObject, InstanceObject, RawFunctionObject,
        RealizedFunctionObject, TypeObject,
    },
    value::{ObjectHeader, Value, atomic_load_value_relaxed, tag},
};
use bex2_runtime::ops::format_value_to_string;
use bex2_scheduler::{
    BexTask, BexTaskStack, CancelTokenInner, Scheduler, ServiceCall, ServiceOutcome,
};
use serde_json::json;

use crate::{
    deadline::{CAUSE_CANCELLED, CAUSE_TIMED_OUT, CallControl, DeadlineTimer},
    decode::{HostCtx, decode_arguments, decode_callable_arguments},
    encode::Encoder,
    handles::{HandleTable, Origin, visit_handles},
    program::{Program, static_str},
};

/// How a call ended. The numbers are part of the C ABI.
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// The function returned; bytes = the result in the typed form.
    Returned = 0,
    /// The function threw; bytes = the thrown value in the self-describing form.
    Threw = 1,
    /// The function panicked; bytes = the panic value in the self-describing form.
    Panicked = 2,
    /// `baml.sys.exit(code)`; bytes = the code as 8-byte little-endian `i64`.
    Exited = 3,
    /// The host cancelled the call (or shut the library down while it ran); no bytes.
    Cancelled = 4,
    /// The call's deadline passed; no bytes.
    TimedOut = 5,
    /// The library refused to carry a value (arguments or result), or could not
    /// run the call; bytes = a UTF-8 message.
    Refused = 6,
}

/// Target kinds of `baml_lib_call`. Part of the C ABI.
pub const TARGET_EXPORT: u32 = 0;
/// A function value the host holds a handle to.
pub const TARGET_CALLABLE: u32 = 1;

/// Default cap on calls in flight (`baml_lib_config.max_calls = 0`). Each
/// started call holds an 8 MiB stack mapping (two kernel mappings), so the cap
/// keeps a library far from Linux's default limit of 65,530 mappings.
pub const DEFAULT_MAX_CALLS: usize = 16_384;

/// Event kinds. Part of the C ABI.
pub const EVENT_FINISHED: u32 = 1;
/// BAML called a host function; the host must answer with `host_reply`.
pub const EVENT_HOST_CALL: u32 = 2;
/// The collector freed a host function value; the host may free its side.
pub const EVENT_HOST_FN_DROPPED: u32 = 3;
/// A task a call started ended with an error nobody awaited.
pub const EVENT_UNHANDLED: u32 = 4;

/// What `next_event` reports about an event (its bytes are copied separately).
#[derive(Clone, Copy)]
pub struct EventHeader {
    pub call: u64,
    pub kind: u32,
    pub status: Status,
    pub len: usize,
    pub reply: u64,
    pub host_fn: u64,
}

/// An event for the host's event loop.
pub struct Event {
    pub call: u64,
    pub kind: u32,
    pub status: Status,
    pub bytes: Vec<u8>,
    pub reply: u64,
    pub host_fn: u64,
}

impl Event {
    pub fn finished(call: u64, status: Status, bytes: Vec<u8>) -> Self {
        Self {
            call,
            kind: EVENT_FINISHED,
            status,
            bytes,
            reply: 0,
            host_fn: 0,
        }
    }

    fn header(&self) -> EventHeader {
        EventHeader {
            call: self.call,
            kind: self.kind,
            status: self.status,
            len: self.bytes.len(),
            reply: self.reply,
            host_fn: self.host_fn,
        }
    }
}

/// The event queue and its wake pipe. Shared (`Arc`) so that a notice from
/// the collector (a host function value freed) can be posted even while the
/// library shuts down.
pub struct EventSink {
    events: Mutex<VecDeque<Event>>,
    wake: WakePipe,
}

impl EventSink {
    pub fn push(&self, ev: Event) {
        let mut q = self
            .events
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let was_empty = q.is_empty();
        q.push_back(ev);
        if was_empty {
            // Under the queue lock, so "pipe readable" tracks "queue non-empty".
            self.wake.signal();
        }
    }

    /// Pops the next event when its bytes fit `out`. `Ok(None)`: no event.
    /// `Err(header)`: too small; the event stays queued.
    fn next(&self, out: &mut [u8]) -> Result<Option<EventHeader>, EventHeader> {
        let mut q = self
            .events
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(front) = q.front() else {
            self.wake.drain();
            return Ok(None);
        };
        let header = front.header();
        if front.bytes.len() > out.len() {
            return Err(header);
        }
        let ev = q.pop_front().expect("front exists");
        out[..ev.bytes.len()].copy_from_slice(&ev.bytes);
        if q.is_empty() {
            self.wake.drain();
        }
        Ok(Some(header))
    }

    fn len(&self) -> usize {
        self.events
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }
}

/// A host-function call waiting for the host.
pub struct HostCallMsg {
    pub reply: u64,
    pub host_fn: u64,
    pub args: Vec<u8>,
}

/// How a `call_sync` (or `reply_sync`) returns.
pub enum SyncOutcome {
    Finished(Status, Vec<u8>),
    /// BAML called a host function; reply with `reply_sync`.
    HostCall(HostCallMsg),
}

/// A task waiting for a host function's result.
pub struct ReplySlot {
    task: *mut BexTask,
    generation: u32,
    call: u64,
    result: Mutex<Option<(u32, Vec<u8>)>>,
}

// SAFETY: `task` is only an id for `wake_task_from_io`, which checks the
// generation and is safe from any thread; nothing here dereferences it.
unsafe impl Send for ReplySlot {}
// SAFETY: as above; `result` is behind a mutex.
unsafe impl Sync for ReplySlot {}

impl ReplySlot {
    /// The host's answer, when it has come.
    #[cfg_attr(not(target_arch = "aarch64"), allow(dead_code))]
    pub fn take_result(&self) -> Option<(u32, Vec<u8>)> {
        self.result
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }
}

/// Where a finished call's result goes.
enum Delivery {
    /// The event queue (an async `call`).
    Queue,
    /// A host thread blocked in `call_sync`.
    Waiter(Arc<SyncSlot>),
}

#[derive(Default)]
struct SyncState {
    result: Option<(Status, Vec<u8>)>,
    host_calls: VecDeque<HostCallMsg>,
    /// Set when shutdown ended the call: the waiter must return without
    /// touching the library, which is being freed.
    shut_down: bool,
}

/// Result slot of one `call_sync`, and the host calls it must serve.
struct SyncSlot {
    state: Mutex<SyncState>,
    thread: Thread,
}

impl SyncSlot {
    fn lock(&self) -> std::sync::MutexGuard<'_, SyncState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn fill(&self, status: Status, bytes: Vec<u8>) {
        self.lock().result = Some((status, bytes));
        self.thread.unpark();
    }

    #[cfg_attr(not(target_arch = "aarch64"), allow(dead_code))]
    fn push_host_call(&self, msg: HostCallMsg) {
        self.lock().host_calls.push_back(msg);
        self.thread.unpark();
    }
}

/// Stack a guest worker runs `call_sync` steps on (decode, the scheduler step,
/// and encode), so the host thread's own stack only needs a few KiB.
#[cfg_attr(not(target_arch = "aarch64"), allow(dead_code))]
const GUEST_STACK: usize = 4 * 1024 * 1024;

/// A registered worker that is IDLE while it sits in the pool, with its stack.
#[cfg_attr(not(target_arch = "aarch64"), allow(dead_code))]
struct Guest {
    worker: Box<OSWorker>,
    stack: Option<BexTaskStack>,
}

// SAFETY: a guest is used by one thread at a time (taken out of the pool under
// its mutex) and never shares its heap-facing state while idle.
unsafe impl Send for Guest {}

/// Most guest workers the pool creates. Each registered worker shrinks every
/// worker's allocation buffer and adds a check to every collection.
#[cfg_attr(not(target_arch = "aarch64"), allow(dead_code))]
const MAX_GUESTS: usize = 16;

/// Settings from `baml_lib_config`.
#[derive(Default, Clone, Copy)]
pub struct Config {
    /// Worker threads; 0 = bex2's default.
    pub workers: u32,
    /// Cap on calls in flight; 0 = [`DEFAULT_MAX_CALLS`].
    pub max_calls: u32,
}

/// The running library of this copy of the code (one per loaded shared
/// library): an `Arc::into_raw` pointer, set by `baml_lib_init` and cleared by
/// `baml_lib_shutdown`. Host closures find their library through it.
pub static ACTIVE: AtomicPtr<Library> = AtomicPtr::new(std::ptr::null_mut());

/// The running library, if any. For host closures, which run inside tasks:
/// shutdown clears `ACTIVE`, then waits for inline steps and joins the
/// workers before it releases its reference, so the library outlives every
/// such use.
#[cfg_attr(not(target_arch = "aarch64"), allow(dead_code))]
pub fn active_library() -> Option<&'static Library> {
    let p = ACTIVE.load(Ordering::Acquire);
    // SAFETY: see above; the reference never outlives the task step using it.
    (!p.is_null()).then(|| unsafe { &*p })
}
/// Successful starts of a library in this process. Each library reports its
/// own number in `stats`, so a host thread that waited across a shutdown and
/// a new init can tell (the wake descriptor's number may be reused). Taken
/// only once nothing else can fail, so it counts successful inits only.
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Library-wide state. One per loaded library, shared through an `Arc` by
/// the C functions and by every request in flight, so a thread still
/// finishing a call after shutdown never touches freed memory.
pub struct Library {
    pub program: Program,
    /// Dropped explicitly by [`Library::stop`], before the rest of the library,
    /// so that requests still held by tasks see `stopped` while they drop (and
    /// the reference cycle library → scheduler → request → library breaks).
    /// Read through [`Library::sched`] only while `active` counts the reader,
    /// or by threads `stop` waits for (the workers).
    sched: UnsafeCell<ManuallyDrop<Arc<Scheduler>>>,
    /// Threads between admitting a call and handing it over (to the
    /// scheduler, or through a guest step). `stop` waits for zero.
    active: AtomicUsize,
    /// Async calls in flight: call id → host cancel token.
    calls: Mutex<HashMap<u64, Arc<CallControl>>>,
    deadlines: Arc<DeadlineTimer>,
    events: Arc<EventSink>,
    /// `call_sync` calls whose thread waits: their host calls go to that thread.
    sync_calls: Mutex<HashMap<u64, Arc<SyncSlot>>>,
    /// Host-function calls waiting for `host_reply`: reply id → slot.
    replies: Mutex<HashMap<u64, Arc<ReplySlot>>>,
    runtime: Arc<bex2_heap::Runtime>,
    /// Results of `call_sync` that did not fit the caller's buffer.
    kept: Mutex<HashMap<u64, (Status, Vec<u8>)>>,
    guests: Mutex<Vec<Guest>>,
    guest_count: AtomicU64,
    describe: Vec<u8>,
    digest: [u8; 32],
    stopped: AtomicBool,
    in_flight: AtomicUsize,
    max_calls: usize,
    stat_sync_inline: AtomicU64,
    stat_sync_submitted: AtomicU64,
    stat_refused_full: AtomicU64,
    /// Boxed so its address (the GC visitor's context) never changes.
    handles: Box<HandleTable>,
    /// Which successful `init` of this process made this library (see `GENERATION`).
    generation: u64,
}

/// The program's static entry points, as linked into the library.
pub struct ProgramTables {
    pub export_table: &'static ExportTable,
    pub export_ext: Option<&'static ExportExt>,
    pub stack_maps: *const usize,
    pub unwind_table: *const UnwindTable,
    pub global_count: usize,
    pub init: Option<ProgramInitFn>,
}

impl Library {
    /// Creates the runtime, runs static program init on the calling thread,
    /// and starts the service workers.
    ///
    /// # Safety
    /// `tables` must come from the program linked into this library.
    pub unsafe fn start(tables: &ProgramTables, config: Config) -> Result<Self, String> {
        if tables.export_table.version != EXPORT_TABLE_VERSION {
            return Err(format!(
                "unsupported export table version {} (expected {EXPORT_TABLE_VERSION})",
                tables.export_table.version
            ));
        }
        // Everything that can fail without side effects comes first.
        let wake = WakePipe::new()?;
        // SAFETY: the export tables are static data emitted by the compiler.
        let program = unsafe { Program::new(tables.export_table, tables.export_ext) };
        let doc = program.describe();
        let digest = crate::program::interface_digest(&doc);
        let describe = serde_json::to_vec(&doc).unwrap_or_default();
        // SAFETY: `stack_maps` is the program's static stack-map table.
        let maps = unsafe { StackMaps::decode(tables.stack_maps) };
        let mut boot = OSWorker::new_standalone(tables.global_count, maps, tables.unwind_table);
        // `args_os`: a non-UTF-8 argument of the host process must not fail `init`.
        boot.runtime.set_argv(
            std::env::args_os()
                .map(|a| a.to_string_lossy().into_owned())
                .collect(),
        );
        let sched = if config.workers == 0 {
            Scheduler::new(Arc::clone(&boot.runtime))
        } else {
            Scheduler::with_worker_count(Arc::clone(&boot.runtime), config.workers as usize)
        };
        if let Some(init) = tables.init {
            // SAFETY: `boot` is this thread's registered worker; `init` is the program's `$init`.
            unsafe { run_program_init(&sched, &mut boot, init) };
            if let Some((exc, _ctx)) = boot.take_exception() {
                // SAFETY: `exc` was just taken from the worker and nothing allocated since.
                let msg = unsafe { format_value_to_string(&mut boot, exc) }
                    .unwrap_or_else(|| "<unprintable exception>".to_string());
                sched.detach();
                return Err(format!("program initialization failed: {msg}"));
            }
        }
        let handles = Box::<HandleTable>::default();
        // SAFETY: the table is boxed (a stable address) and removed from the
        // scheduler in `stop` before it is dropped; the visitor never allocates.
        unsafe {
            sched.add_extra_roots(
                visit_handles,
                std::ptr::from_ref(&*handles).cast::<c_void>(),
            );
        }
        if let Err(e) = sched.start_service() {
            sched.remove_extra_roots(std::ptr::from_ref(&*handles).cast::<c_void>());
            sched.detach();
            return Err(e);
        }
        boot.enter_idle();
        let deadlines = DeadlineTimer::new(&sched);
        let max_calls = if config.max_calls == 0 {
            DEFAULT_MAX_CALLS
        } else {
            config.max_calls as usize
        };
        let boot_guest = Guest {
            worker: boot,
            stack: BexTaskStack::try_allocate(GUEST_STACK),
        };
        let runtime = Arc::clone(&sched.runtime);
        Ok(Self {
            program,
            sched: UnsafeCell::new(ManuallyDrop::new(sched)),
            active: AtomicUsize::new(0),
            calls: Mutex::new(HashMap::new()),
            deadlines,
            events: Arc::new(EventSink {
                events: Mutex::new(VecDeque::new()),
                wake,
            }),
            sync_calls: Mutex::new(HashMap::new()),
            replies: Mutex::new(HashMap::new()),
            runtime,
            kept: Mutex::new(HashMap::new()),
            guests: Mutex::new(vec![boot_guest]),
            guest_count: AtomicU64::new(1),
            describe,
            digest,
            stopped: AtomicBool::new(false),
            in_flight: AtomicUsize::new(0),
            max_calls,
            stat_sync_inline: AtomicU64::new(0),
            stat_sync_submitted: AtomicU64::new(0),
            stat_refused_full: AtomicU64::new(0),
            handles,
            generation: GENERATION.fetch_add(1, Ordering::Relaxed) + 1,
        })
    }

    /// Installs the hooks that need the library's final address (it lives in
    /// an `Arc` from here on): failed spawned tasks are watched for `Unhandled`.
    pub fn install(self: &Arc<Self>) {
        // SAFETY: the context is this library, which outlives the scheduler's
        // use of the hook: `stop` clears it after joining the workers.
        unsafe {
            self.sched()
                .set_task_failed_hook(Some((on_task_failed, Arc::as_ptr(self).cast::<c_void>())));
        }
    }

    /// The scheduler (see the field for who may call this).
    fn sched(&self) -> &Arc<Scheduler> {
        // SAFETY: `stop` drops it only after `stopped` is set and `active` is
        // zero, and after joining the workers; callers are counted in `active`
        // (or are workers), so none runs after that.
        unsafe { &*self.sched.get() }
    }

    /// Counts the caller in `active` unless the library is stopping.
    fn enter(&self) -> Option<Active<'_>> {
        // SeqCst on both sides: either this sees `stopped`, or `stop` sees the count.
        self.active.fetch_add(1, Ordering::SeqCst);
        if self.stopped.load(Ordering::SeqCst) {
            self.active.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        Some(Active(self))
    }

    /// Stops the library: refuses new calls, waits until no thread is
    /// admitting a call or running one through a guest (a `call_sync` that
    /// computes without waiting finishes first), stops the workers and
    /// releases the runtime. Calls that are still waiting end: a blocked
    /// `call_sync` returns `Cancelled`; async calls end without an event.
    /// The memory itself is freed when the last `Arc` goes.
    ///
    /// Call once, with no other library call running except `call_sync`.
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        while self.active.load(Ordering::SeqCst) != 0 {
            thread::sleep(Duration::from_micros(200));
        }
        self.deadlines.shutdown();
        self.sched().stop_service();
        // SAFETY: no worker runs any more; clearing needs no context.
        unsafe { self.sched().set_task_failed_hook(None) };
        self.sched()
            .remove_extra_roots(std::ptr::from_ref(&*self.handles).cast::<c_void>());
        self.sched().detach();
        let guests = std::mem::take(&mut *self.guests.lock().unwrap());
        // Dropping the scheduler drops the requests still held by tasks; each one
        // sees `stopped` and wakes its `call_sync` waiter with `Cancelled`.
        // SAFETY: dropped exactly once, here: no thread is counted in `active`,
        // new ones see `stopped`, and the workers are joined, so nothing reads
        // `sched` afterwards (requests that drop below only read `stopped`).
        unsafe { ManuallyDrop::drop(&mut *self.sched.get()) };
        drop(guests);
    }

    pub fn describe(&self) -> &[u8] {
        &self.describe
    }

    pub fn digest(&self) -> &[u8; 32] {
        &self.digest
    }

    pub fn wake_fd(&self) -> i32 {
        self.events.wake.read_fd()
    }

    /// Counters for monitoring and tests, as JSON.
    pub fn stats(&self) -> Vec<u8> {
        let doc = json!({
            "calls_in_flight": self.in_flight.load(Ordering::Relaxed),
            "max_calls": self.max_calls,
            "sync_inline": self.stat_sync_inline.load(Ordering::Relaxed),
            "sync_submitted": self.stat_sync_submitted.load(Ordering::Relaxed),
            "refused_full": self.stat_refused_full.load(Ordering::Relaxed),
            "generation": self.generation,
            "guests": self.guest_count.load(Ordering::Relaxed),
            "events_queued": self.events.len(),
            "host_calls_waiting": self.replies.lock().unwrap().len(),
            "results_kept": self.kept.lock().unwrap().len(),
            "handles": self.handles.live(),
        });
        serde_json::to_vec(&doc).unwrap_or_default()
    }

    #[allow(clippy::unused_self)]
    fn new_call_id(&self) -> u64 {
        // Process-wide: ids never repeat across shutdown and init, so a stale
        // id from an earlier library never names a new call.
        static NEXT_CALL: AtomicU64 = AtomicU64::new(1);
        NEXT_CALL.fetch_add(1, Ordering::Relaxed)
    }

    /// Checks the target and the deadline; returns the function to run.
    fn resolve(&self, target_kind: u32, target: u64, timeout_ms: u64) -> Result<Target, String> {
        let _ = timeout_ms;
        match target_kind {
            TARGET_EXPORT => {
                let id =
                    u32::try_from(target).map_err(|_| format!("no function with id {target}"))?;
                let f = self
                    .program
                    .func(id)
                    .ok_or_else(|| format!("no function with id {target}"))?;
                if !cfg!(target_arch = "aarch64") && self.program.info(id).may_wait {
                    let name = &self.program.info(id).qualified;
                    return Err(match self.program.wait_hook {
                        Some(hook) => format!(
                            "function `{name}` counts as able to wait because class hook \
                             `{hook}` can wait (class hooks run during collections, \
                             comparisons, interpolation and JSON, which any function can \
                             reach), and this platform cannot switch tasks yet"
                        ),
                        None => format!(
                            "function `{name}` can wait (sleep, await, spawn, I/O, or a call \
                             through a function value), and this platform cannot switch tasks \
                             yet"
                        ),
                    });
                }
                Ok(Target::Export(f, id))
            }
            TARGET_CALLABLE => {
                if self.handles.contains(target) {
                    Ok(Target::Callable(target))
                } else {
                    Err(format!("unknown or released handle {target:#x}"))
                }
            }
            other => Err(format!("unknown target kind {other}")),
        }
    }

    /// Admits one more call, or refuses it when `max_calls` are in flight.
    fn admit(&self) -> Result<(), String> {
        let n = self.in_flight.fetch_add(1, Ordering::AcqRel);
        if n >= self.max_calls {
            self.in_flight.fetch_sub(1, Ordering::AcqRel);
            self.stat_refused_full.fetch_add(1, Ordering::Relaxed);
            return Err(format!(
                "too many calls in flight ({} allowed); retry when some finish",
                self.max_calls
            ));
        }
        Ok(())
    }

    /// Starts an async call. The result arrives as an event.
    pub fn call(
        self: &Arc<Self>,
        target_kind: u32,
        target: u64,
        args: &[u8],
        timeout_ms: u64,
    ) -> u64 {
        let call = self.new_call_id();
        let Some(_active) = self.enter() else {
            self.events.push(Event::finished(
                call,
                Status::Refused,
                b"the library is shutting down".to_vec(),
            ));
            return call;
        };
        let target = match self
            .resolve(target_kind, target, timeout_ms)
            .and_then(|t| self.admit().map(|()| t))
        {
            Ok(t) => t,
            Err(why) => {
                self.events
                    .push(Event::finished(call, Status::Refused, why.into_bytes()));
                return call;
            }
        };
        let (ctl, token) = CallControl::new(timeout_ms != 0);
        if timeout_ms != 0 {
            self.deadlines.arm(&ctl, Duration::from_millis(timeout_ms));
        }
        self.calls.lock().unwrap().insert(call, Arc::clone(&ctl));
        let req = Box::new(Request {
            lib: Arc::clone(self),
            call,
            target,
            callable: None,
            args: args.to_vec(),
            delivery: Some(Delivery::Queue),
            ctl,
        });
        self.sched().submit_service_call(req, token);
        call
    }

    /// Runs a call on the calling thread until it finishes or first waits,
    /// then waits for its result. Returns `(call id, status, bytes)`.
    pub fn call_sync(
        self: &Arc<Self>,
        target_kind: u32,
        target: u64,
        args: &[u8],
        timeout_ms: u64,
    ) -> (u64, SyncOutcome) {
        let call = self.new_call_id();
        // Counted until the call is handed over (or its guest step returns):
        // `stop` waits for that, so it never stops a step that is running.
        let Some(active) = self.enter() else {
            return (
                call,
                SyncOutcome::Finished(Status::Refused, b"the library is shutting down".to_vec()),
            );
        };
        let target = match self
            .resolve(target_kind, target, timeout_ms)
            .and_then(|t| self.admit().map(|()| t))
        {
            Ok(t) => t,
            Err(why) => {
                return (
                    call,
                    SyncOutcome::Finished(Status::Refused, why.into_bytes()),
                );
            }
        };
        let slot = Arc::new(SyncSlot {
            state: Mutex::new(SyncState::default()),
            thread: thread::current(),
        });
        self.sync_calls
            .lock()
            .unwrap()
            .insert(call, Arc::clone(&slot));
        let (ctl, token) = CallControl::new(timeout_ms != 0);
        if timeout_ms != 0 {
            self.deadlines.arm(&ctl, Duration::from_millis(timeout_ms));
        }
        let req = Box::new(Request {
            lib: Arc::clone(self),
            call,
            target,
            callable: None,
            args: args.to_vec(),
            delivery: Some(Delivery::Waiter(Arc::clone(&slot))),
            ctl,
        });
        self.start_sync(req, token);
        drop(active);
        (call, self.wait_sync(call, &slot))
    }

    /// Waits until the sync call finishes or needs a host function, whichever
    /// comes first (host calls first: they hold a task).
    fn wait_sync(&self, call: u64, slot: &Arc<SyncSlot>) -> SyncOutcome {
        loop {
            {
                let mut st = slot.lock();
                if st.shut_down {
                    let (status, bytes) =
                        st.result.take().unwrap_or((Status::Cancelled, Vec::new()));
                    return SyncOutcome::Finished(status, bytes);
                }
                if let Some(msg) = st.host_calls.pop_front() {
                    return SyncOutcome::HostCall(msg);
                }
                if let Some((status, bytes)) = st.result.take() {
                    drop(st);
                    // Stop routing host calls here, then serve any that slipped in.
                    self.sync_calls.lock().unwrap().remove(&call);
                    let mut st = slot.lock();
                    if let Some(msg) = st.host_calls.pop_front() {
                        st.result = Some((status, bytes));
                        self.sync_calls
                            .lock()
                            .unwrap()
                            .insert(call, Arc::clone(slot));
                        return SyncOutcome::HostCall(msg);
                    }
                    return SyncOutcome::Finished(status, bytes);
                }
            }
            thread::park();
        }
    }

    /// Answers a host call (any thread). Returns `false` for an unknown or
    /// already answered reply id (for example, the call was cancelled).
    pub fn host_reply(&self, reply: u64, status: u32, bytes: &[u8]) -> bool {
        let Some(slot) = self.replies.lock().unwrap().remove(&reply) else {
            return false;
        };
        *slot
            .result
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((status, bytes.to_vec()));
        // SAFETY: the runtime is alive (the library is); the wake is generation-checked
        // and safe from any thread; it touches no BAML heap memory.
        unsafe {
            bex2_scheduler::wake_task_from_io(
                Arc::as_ptr(&self.runtime),
                slot.task,
                slot.generation,
            );
        }
        true
    }

    /// Answers a host call made during a `call_sync`, then keeps waiting for
    /// that call. `None`: the reply id is unknown, or its call is not a waiting
    /// sync call (the answer was still delivered when the id was known).
    pub fn reply_sync(&self, reply: u64, status: u32, bytes: &[u8]) -> Option<(u64, SyncOutcome)> {
        let call = self.replies.lock().unwrap().get(&reply).map(|s| s.call)?;
        if !self.host_reply(reply, status, bytes) {
            return None;
        }
        let slot = self.sync_calls.lock().unwrap().get(&call).cloned()?;
        Some((call, self.wait_sync(call, &slot)))
    }

    /// Registers a task waiting for a host function (on the task's worker).
    #[cfg_attr(not(target_arch = "aarch64"), allow(dead_code))]
    pub fn register_reply(
        &self,
        task: *mut BexTask,
        generation: u32,
        call: u64,
    ) -> (u64, Arc<ReplySlot>) {
        let reply = self.new_call_id();
        let slot = Arc::new(ReplySlot {
            task,
            generation,
            call,
            result: Mutex::new(None),
        });
        self.replies
            .lock()
            .unwrap()
            .insert(reply, Arc::clone(&slot));
        (reply, slot)
    }

    /// Forgets a reply nobody will wait for (the task was cancelled).
    #[cfg_attr(not(target_arch = "aarch64"), allow(dead_code))]
    pub fn forget_reply(&self, reply: u64) {
        self.replies.lock().unwrap().remove(&reply);
    }

    /// Hands a host call to the thread blocked in `call_sync` for `call`, or
    /// to the event queue.
    #[cfg_attr(not(target_arch = "aarch64"), allow(dead_code))]
    pub fn deliver_host_call(&self, call: u64, msg: HostCallMsg) {
        let map = self.sync_calls.lock().unwrap();
        if let Some(slot) = map.get(&call) {
            slot.push_host_call(msg);
            return;
        }
        drop(map);
        self.events.push(Event {
            call,
            kind: EVENT_HOST_CALL,
            status: Status::Returned,
            bytes: msg.args,
            reply: msg.reply,
            host_fn: msg.host_fn,
        });
    }

    /// Runs the first step of a sync call through a guest worker on the
    /// guest's own stack, or hands it to the service workers.
    fn start_sync(&self, req: Box<Request>, token: Arc<CancelTokenInner>) {
        #[cfg(target_arch = "aarch64")]
        if let Some(mut guest) = self.take_guest() {
            let top = guest.stack.as_ref().map(BexTaskStack::stack_hi);
            if let Some(top) = top {
                self.stat_sync_inline.fetch_add(1, Ordering::Relaxed);
                let sched = self.sched();
                let worker = &mut guest.worker;
                let mut job = Some((req, token));
                let mut run = || {
                    if let Some((req, token)) = job.take() {
                        // SAFETY: the guest is IDLE (pool invariant) and owned by this
                        // thread until it is given back.
                        unsafe { sched.run_service_inline(worker, req, token) };
                    }
                };
                // SAFETY: the guest's stack is used only by this thread while it
                // holds the guest; `stack_hi` is its 16-byte-aligned top.
                let ok = unsafe { crate::stack_switch::run_on_stack(top, &mut run) };
                if ok {
                    self.give_back_guest(guest);
                } else {
                    // Unknown state: unregister the guest instead of reusing it.
                    self.guest_count.fetch_sub(1, Ordering::Relaxed);
                    drop(guest);
                }
                return;
            }
            // Its stack could not be mapped: unregister it rather than pool a
            // guest that every later call would skip.
            self.guest_count.fetch_sub(1, Ordering::Relaxed);
            drop(guest);
        }
        self.stat_sync_submitted.fetch_add(1, Ordering::Relaxed);
        self.sched().submit_service_call(req, token);
    }

    #[cfg(target_arch = "aarch64")]
    fn take_guest(&self) -> Option<Guest> {
        if let Some(g) = self.guests.lock().unwrap().pop() {
            return Some(g);
        }
        if self.guest_count.fetch_add(1, Ordering::Relaxed) >= MAX_GUESTS as u64 {
            self.guest_count.fetch_sub(1, Ordering::Relaxed);
            return None;
        }
        let mut worker = OSWorker::new(Arc::clone(&self.sched().runtime));
        // A new worker starts RUNNING_BAML; a pooled guest must be IDLE.
        worker.enter_idle();
        Some(Guest {
            worker,
            stack: BexTaskStack::try_allocate(GUEST_STACK),
        })
    }

    #[cfg(target_arch = "aarch64")]
    fn give_back_guest(&self, g: Guest) {
        self.guests.lock().unwrap().push(g);
    }

    /// Fires the cancel token of an async call in flight. Returns `false` when
    /// the call is unknown or already finished.
    ///
    /// The token fires under the `calls` lock, and `finish` removes the call
    /// under the same lock before it reads the token: either the cancel comes
    /// first and the call reports `Cancelled`, or the call has already
    /// finished and the cancel returns `false`. Never `true` with `Returned`.
    pub fn cancel(&self, call: u64) -> bool {
        let calls = self.calls.lock().unwrap();
        match calls.get(&call) {
            Some(c) => {
                c.cancel(self.sched());
                true
            }
            None => false,
        }
    }

    #[cfg_attr(not(target_arch = "aarch64"), allow(dead_code))]
    pub fn handles(&self) -> &HandleTable {
        &self.handles
    }

    /// Forgets a handle. Returns `false` for an unknown or released handle.
    pub fn release(&self, handle: u64) -> bool {
        self.handles.release(handle)
    }

    /// Keeps a `call_sync` result that did not fit the caller's buffer.
    pub fn keep(&self, call: u64, status: Status, bytes: Vec<u8>) {
        self.kept.lock().unwrap().insert(call, (status, bytes));
    }

    /// Copies a kept result into `out` and forgets it, or returns the needed
    /// length (keeping it) when `out` is too small. `None`: unknown call.
    pub fn take(&self, call: u64, out: &mut [u8]) -> Option<Result<usize, usize>> {
        let mut kept = self.kept.lock().unwrap();
        let (_, bytes) = kept.get(&call)?;
        if bytes.len() > out.len() {
            return Some(Err(bytes.len()));
        }
        let n = bytes.len();
        out[..n].copy_from_slice(bytes);
        kept.remove(&call);
        Some(Ok(n))
    }

    /// Pops the next event when its bytes fit `out`. `Ok(None)`: no event.
    /// `Err(header)`: too small; the event stays queued.
    pub fn next_event(&self, out: &mut [u8]) -> Result<Option<EventHeader>, EventHeader> {
        self.events.next(out)
    }

    /// Routes a finished call's result to its waiter or the event queue.
    fn deliver(&self, call: u64, delivery: Delivery, status: Status, bytes: Vec<u8>) {
        self.in_flight.fetch_sub(1, Ordering::AcqRel);
        match delivery {
            Delivery::Waiter(slot) => slot.fill(status, bytes),
            Delivery::Queue => {
                self.calls.lock().unwrap().remove(&call);
                self.events.push(Event::finished(call, status, bytes));
            }
        }
    }

    /// Status and bytes of a finished task (see `Status` for the rules).
    ///
    /// # Safety
    /// Runs on a `RUNNING_BAML` worker outside any task; `task` is the call's
    /// live slot, whose values stay rooted while this runs (it does not allocate).
    unsafe fn outcome(
        &self,
        worker: &mut OSWorker,
        task: *mut BexTask,
        return_ty: *const TypeObject,
        origin: Origin,
        cause: u8,
    ) -> (Status, Vec<u8>) {
        // A cancelled or timed-out call reports so even if BAML code caught the
        // cancellation and returned normally: the host asked for it to stop.
        // When both fired, the first one decides.
        match cause {
            CAUSE_CANCELLED => return (Status::Cancelled, Vec::new()),
            CAUSE_TIMED_OUT => return (Status::TimedOut, Vec::new()),
            _ => {}
        }
        // SAFETY: live task slot.
        let t = unsafe { &*task };
        let mut enc = Encoder::new(&self.program, &self.handles, worker).with_origin(origin);
        if t.has_exception == 0 {
            // SAFETY: `boot_out` is the rooted result; encoding does not allocate
            // (a null type means the self-describing form).
            return match unsafe { enc.encode(t.boot_out, return_ty, 0) } {
                Ok(()) => (Status::Returned, enc.out),
                Err(e) => {
                    enc.roll_back();
                    (
                        Status::Refused,
                        format!("cannot copy the result: {e}").into_bytes(),
                    )
                }
            };
        }
        let e = t.thrown_value;
        // SAFETY: `e` is the rooted thrown value.
        if let Some(code) = unsafe { exit_code(e) } {
            return (Status::Exited, code.to_le_bytes().to_vec());
        }
        // A runtime panic raised as a message string reaches the host as an
        // instance of its `baml.panics` class, with status Panicked.
        // SAFETY: as above.
        if let Ok(true) = unsafe { enc.encode_runtime_panic(e) } {
            return (Status::Panicked, enc.out);
        }
        let status = if is_panic(e) {
            Status::Panicked
        } else {
            Status::Threw
        };
        // SAFETY: as above.
        match unsafe { enc.encode_dynamic(e, 0) } {
            Ok(()) => (status, enc.out),
            Err(err) => {
                enc.roll_back();
                (
                    Status::Refused,
                    format!("cannot copy the thrown value: {err}").into_bytes(),
                )
            }
        }
    }
}

/// `baml.panics.Exit { code }` → its code.
///
/// # Safety
/// `e` must be a live value.
unsafe fn exit_code(e: Value) -> Option<i64> {
    if e.type_id() != tag::INSTANCE {
        return None;
    }
    let inst = e.as_ptr_unchecked().cast::<InstanceObject>();
    // SAFETY: live instance with a static class.
    let class = unsafe { (*inst).class };
    if class.is_null() {
        return None;
    }
    // SAFETY: static class object.
    let cls = unsafe { &*class };
    // `baml.panics.Exit`: a panic class named `Exit` in the `baml` package.
    // SAFETY: static class name and package.
    let (name, pkg) = unsafe {
        (
            static_str(cls.name_ptr, cls.name_len),
            static_str(cls.package_ptr, cls.package_len),
        )
    };
    if cls.is_panic == 0 || name != "Exit" || pkg != "baml" || cls.field_count < 1 {
        return None;
    }
    // SAFETY: field 0 (`code`) lies after the generic slots.
    let v = unsafe {
        atomic_load_value_relaxed(InstanceObject::slots_ptr(inst).add(cls.generic_count as usize))
    };
    v.as_int()
}

/// Whether a thrown value is a panic (panic classes and runtime panics carry
/// the panic bit on their object header).
fn is_panic(e: Value) -> bool {
    match e.as_ptr() {
        // SAFETY: a heap value points at a live object starting with its header.
        Some(p) if tag::is_heap_tag(e.type_id()) => unsafe {
            (*p.cast::<ObjectHeader>()).is_panic()
        },
        _ => false,
    }
}

/// Runs the program's static init with `boot`. On aarch64 the scheduler runs
/// it as a task on a stack of its own. Elsewhere it runs on the calling
/// thread, so it runs here on a library thread with a known stack and a
/// stack limit: a deep initializer then fails `init` with `StackOverflow`
/// instead of overflowing the host thread's stack.
///
/// # Safety
/// As [`Scheduler::run_program_init_once`].
unsafe fn run_program_init(sched: &Arc<Scheduler>, boot: &mut OSWorker, init: ProgramInitFn) {
    #[cfg(target_arch = "aarch64")]
    {
        // SAFETY: forwarded contract.
        unsafe { sched.run_program_init_once(boot, init) };
    }
    #[cfg(not(target_arch = "aarch64"))]
    {
        /// Stack of the init thread.
        const INIT_STACK: usize = 16 * 1024 * 1024;
        /// Below the first frame of the thread: the part of its stack above
        /// that frame, and the guard page, are well within this.
        const SLACK: usize = 256 * 1024;
        struct SendPtr(*mut OSWorker);
        // SAFETY: the worker is used by one thread at a time: the init thread
        // while the caller waits for it in `scope`.
        unsafe impl Send for SendPtr {}
        let w = SendPtr(boot);
        let ran = thread::scope(|s| {
            thread::Builder::new()
                .name("baml-lib-init".into())
                .stack_size(INIT_STACK)
                .spawn_scoped(s, move || {
                    let w = w;
                    let here = 0u8;
                    let top = std::ptr::addr_of!(here) as usize;
                    let limit = top - INIT_STACK + SLACK + bex2_scheduler::RUNTIME_STACK_RESERVE;
                    // SAFETY: see `SendPtr`; the worker is registered and RUNNING_BAML.
                    let boot = unsafe { &mut *w.0 };
                    boot.set_task_stack_limit(limit as *mut u8);
                    // SAFETY: forwarded contract.
                    unsafe { sched.run_program_init_once(boot, init) };
                    boot.set_task_stack_limit(std::ptr::null_mut());
                })
                .map(|h| h.join().is_ok())
                .unwrap_or(false)
        });
        if !ran {
            boot.throw_message("program initialization could not run (no init thread)");
        }
    }
}

/// A failed task's error, kept until its future is collected: reported as
/// `Unhandled` if nobody observed the failure by then, dropped otherwise.
struct UnhandledNote {
    sink: Weak<EventSink>,
    call: u64,
    status: Status,
    bytes: Vec<u8>,
}

/// The scheduler's failed-task hook (on a worker, outside any task): the
/// error is copied to bytes now (encoding reads the heap and never
/// allocates), and the future is watched. Whether anyone awaited the task is
/// known only when its future becomes garbage (see `Heap::watch_future`).
unsafe fn on_task_failed(
    ctx: *const c_void,
    worker: &mut OSWorker,
    call: u64,
    future: Value,
    error: Value,
) {
    // SAFETY: `install` passes the live library.
    let lib = unsafe { &*ctx.cast::<Library>() };
    let mut enc = Encoder::new(&lib.program, &lib.handles, worker);
    // SAFETY: `error` is the live thrown value, held by the settled future.
    if let Ok(true) = unsafe { enc.encode_runtime_panic(error) } {
        let note = Box::into_raw(Box::new(UnhandledNote {
            sink: Arc::downgrade(&lib.events),
            call,
            status: Status::Panicked,
            bytes: std::mem::take(&mut enc.out),
        }));
        worker.watch_future(
            future,
            report_unhandled,
            forget_unhandled,
            note.cast::<c_void>(),
        );
        return;
    }
    // SAFETY: as above.
    let (status, bytes) = match unsafe { enc.encode_dynamic(error, 0) } {
        // A handle in a report that may never be sent would never be released.
        Ok(()) if enc.issued_handles() => {
            enc.roll_back();
            (
                Status::Refused,
                b"cannot copy the error: it holds a value that crosses as a handle".to_vec(),
            )
        }
        Ok(()) => (
            if is_panic(error) {
                Status::Panicked
            } else {
                Status::Threw
            },
            std::mem::take(&mut enc.out),
        ),
        Err(e) => {
            enc.roll_back();
            (
                Status::Refused,
                format!("cannot copy the error: {e}").into_bytes(),
            )
        }
    };
    let note = Box::into_raw(Box::new(UnhandledNote {
        sink: Arc::downgrade(&lib.events),
        call,
        status,
        bytes,
    }));
    worker.watch_future(
        future,
        report_unhandled,
        forget_unhandled,
        note.cast::<c_void>(),
    );
}

/// The failed task's future died unobserved: tell the host.
unsafe extern "C" fn report_unhandled(data: *mut c_void) {
    // SAFETY: the `Box<UnhandledNote>` made in `on_task_failed`, used once.
    let note = unsafe { Box::from_raw(data.cast::<UnhandledNote>()) };
    if let Some(sink) = note.sink.upgrade() {
        sink.push(Event {
            call: note.call,
            kind: EVENT_UNHANDLED,
            status: note.status,
            bytes: note.bytes,
            reply: 0,
            host_fn: 0,
        });
    }
}

/// The failed task's future died after someone observed it: nothing to report.
unsafe extern "C" fn forget_unhandled(data: *mut c_void) {
    // SAFETY: as in `report_unhandled`.
    drop(unsafe { Box::from_raw(data.cast::<UnhandledNote>()) });
}

/// Counts a thread in [`Library::active`] while it lives.
struct Active<'a>(&'a Library);

impl Drop for Active<'_> {
    fn drop(&mut self) {
        self.0.active.fetch_sub(1, Ordering::SeqCst);
    }
}

// SAFETY: every field is `Sync` except `sched`, whose access rules are on the field.
unsafe impl Sync for Library {}
// SAFETY: as above; the library is shared, never moved between threads by value.
unsafe impl Send for Library {}

/// What a call runs.
enum Target {
    /// An exported function and its id (typed arguments and result).
    Export(&'static ExportedFunc, u32),
    /// A function value the host holds by handle (self-describing arguments and result).
    Callable(u64),
}

/// How a call through a function value lays out its arguments, found on the
/// worker in [`ServiceCall::entry`].
#[derive(Clone, Copy)]
struct CallableLayout {
    /// The function value goes in `args[0]` (a closure).
    closure: bool,
    /// The bound receiver goes in `args[0]` (a bound method).
    bound: bool,
    /// The function value's exact declared signature (the host's arguments
    /// are checked against it).
    sig: &'static FnSig,
}

/// One host call, as handed to the scheduler. Plain data: no BAML values.
struct Request {
    lib: Arc<Library>,
    call: u64,
    target: Target,
    callable: Option<CallableLayout>,
    args: Vec<u8>,
    /// Taken when the result is delivered; still set in `Drop` means the call
    /// never finished normally (a panic, or shutdown).
    delivery: Option<Delivery>,
    ctl: Arc<CallControl>,
}

impl Drop for Request {
    fn drop(&mut self) {
        let Some(delivery) = self.delivery.take() else {
            return;
        };
        if self.lib.stopped.load(Ordering::SeqCst) {
            // Shutdown: only a blocked `call_sync` thread hears about it.
            if let Delivery::Waiter(slot) = delivery {
                slot.lock().shut_down = true;
                slot.fill(Status::Cancelled, Vec::new());
            }
            return;
        }
        self.lib.deliver(
            self.call,
            delivery,
            Status::Refused,
            b"the library failed while running this call".to_vec(),
        );
    }
}

impl ServiceCall for Request {
    fn call_tag(&self) -> u64 {
        self.call
    }

    fn entry(&mut self, _worker: &mut OSWorker) -> Result<(TrampolineFn, usize), String> {
        let handle = match self.target {
            Target::Export(f, _) => return Ok((f.trampoline, f.param_count)),
            Target::Callable(h) => h,
        };
        // On the worker: reading the function object is allowed, and nothing
        // allocates before `decode` stores it into the task's arguments.
        let (v, origin) = self
            .lib
            .handles
            .get_with_origin(handle)
            .ok_or_else(|| format!("unknown or released handle {handle:#x}"))?;
        // A function value carries no signature at run time: the library only
        // calls one whose exact declared type it issued the handle under.
        // SAFETY: a non-null signature is static `.rodata`.
        let sig = unsafe { origin.sig.as_ref() }
            .filter(|s| s.checked == 1)
            .ok_or(
                "this function value's type is not known exactly (it was not returned as a \
                 whole result of an exact function type), so the library cannot check its \
                 arguments",
            )?;
        let p = v.as_ptr_unchecked();
        // SAFETY: the tag says which object `p` is; each has its trampoline at a
        // fixed field. The objects are live (the worker is running).
        let (fn_ptr, bound) = unsafe {
            match v.type_id() {
                tag::CLOSURE
                    if crate::hostfn::is_host_closure_entry(
                        (*p.cast::<ClosureObject>()).fn_ptr,
                    ) =>
                {
                    return Err("a host function cannot be called through the library".into());
                }
                tag::CLOSURE => ((*p.cast::<ClosureObject>()).fn_ptr, false),
                tag::BOUND_METHOD => ((*p.cast::<BoundMethodObject>()).fn_ptr, true),
                tag::RAW_FUNCTION => ((*p.cast::<RawFunctionObject>()).fn_ptr, false),
                tag::REALIZED_FUNCTION => ((*p.cast::<RealizedFunctionObject>()).fn_ptr, false),
                tag::HOST_CLOSURE => {
                    return Err("a host function cannot be called through the library".into());
                }
                _ => return Err("the handle does not name a function".into()),
            }
        };
        let (arity, flags) = self
            .lib
            .program
            .callable(fn_ptr)
            .ok_or("the function value has no entry this library knows")?;
        if !cfg!(target_arch = "aarch64") && flags & CALLABLE_FLAG_MAY_WAIT != 0 {
            return Err(
                "this function value can wait, and this platform cannot switch tasks yet".into(),
            );
        }
        let arity = arity as usize;
        let closure = flags & CALLABLE_FLAG_CLOSURE != 0;
        let (expected, argc) = if closure {
            (arity, arity + 1)
        } else if bound {
            (arity.saturating_sub(1), arity)
        } else {
            (arity, arity)
        };
        if expected != sig.param_count {
            return Err("the function value does not match its declared type".into());
        }
        self.callable = Some(CallableLayout {
            closure,
            bound,
            sig,
        });
        // SAFETY: `fn_ptr` is one of the program's trampolines (it is in the
        // table the compiler emitted), all of which have this signature.
        let tramp = unsafe { std::mem::transmute::<*const u8, TrampolineFn>(fn_ptr) };
        Ok((tramp, argc))
    }

    unsafe fn decode(
        &mut self,
        worker: &mut OSWorker,
        args: *mut Value,
        _argc: usize,
    ) -> Result<(), String> {
        let (mark, ext_mark) = (worker.root_mark(), worker.external_root_mark());
        let (lib, bytes, layout) = (&*self.lib, &self.args, self.callable);
        let host = HostCtx {
            sink: Arc::clone(&self.lib.events),
            call: self.call,
        };
        let target = match self.target {
            Target::Export(_, id) => Ok(id),
            Target::Callable(h) => Err(h),
        };
        // SAFETY: the scheduler passes `argc` GC-scanned slots and calls this on a
        // RUNNING_BAML worker outside any task.
        let decoded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
            match (target, layout) {
                (Ok(func), _) => decode_arguments(
                    &lib.program,
                    &lib.handles,
                    Some(&host),
                    &mut *worker,
                    func,
                    bytes,
                    args,
                ),
                (Err(handle), Some(layout)) => {
                    let mut skip = 0;
                    if layout.closure || layout.bound {
                        let v = lib
                            .handles
                            .get(handle)
                            .ok_or("the handle was released while the call started")?;
                        let first = if layout.bound {
                            // The receiver of a live bound method (read before any allocation).
                            atomic_load_value_relaxed(
                                &raw const (*v.as_ptr_unchecked().cast::<BoundMethodObject>())
                                    .receiver,
                            )
                        } else {
                            v
                        };
                        // `args` is GC-scanned; the value is stored before anything allocates.
                        *args = first;
                        skip = 1;
                    }
                    decode_callable_arguments(
                        &lib.program,
                        &lib.handles,
                        &mut *worker,
                        layout.sig,
                        bytes,
                        args,
                        skip,
                    )
                }
                (Err(_), None) => Err("call layout missing".to_string()),
            }
        }));
        match decoded {
            Ok(r) => r,
            Err(_) => {
                // A Rust panic (an allocation failure, a bug) must not unwind through the
                // scheduler: undo the decoder's roots and refuse the call.
                worker.pop_roots_to(mark);
                worker.pop_external_roots_to(ext_mark);
                let _ = worker.take_exception();
                Err("the library failed while decoding the arguments".to_string())
            }
        }
    }

    unsafe fn finish(
        mut self: Box<Self>,
        worker: &mut OSWorker,
        task: *mut BexTask,
        outcome: ServiceOutcome,
    ) {
        // Completion against `cancel`: see `Library::cancel`. A cancel that
        // returned OK always ends as Cancelled, even after refused arguments.
        if matches!(self.delivery, Some(Delivery::Queue)) {
            self.lib.calls.lock().unwrap().remove(&self.call);
        }
        let cause = self.ctl.cause();
        let (status, bytes) = match outcome {
            ServiceOutcome::Refused(_) if cause == CAUSE_CANCELLED => {
                (Status::Cancelled, Vec::new())
            }
            ServiceOutcome::Refused(_) if cause == CAUSE_TIMED_OUT => {
                (Status::TimedOut, Vec::new())
            }
            ServiceOutcome::Refused(why) => (Status::Refused, why.into_bytes()),
            ServiceOutcome::Completed => {
                let return_ty = match self.target {
                    Target::Export(f, _) => f.return_ty,
                    Target::Callable(_) => std::ptr::null(),
                };
                // A function value or future returned as the whole result is
                // issued under the declared return type (so it can be passed back).
                let origin = match self.target {
                    Target::Export(_, id) => {
                        let info = self.lib.program.info(id);
                        Origin {
                            type_hash: info.return_hash,
                            sig: info.return_sig.map_or(std::ptr::null(), std::ptr::from_ref),
                        }
                    }
                    Target::Callable(_) => Origin::UNKNOWN,
                };
                // SAFETY: forwarded scheduler contract (live slot, no parking).
                unsafe { self.lib.outcome(worker, task, return_ty, origin, cause) }
            }
        };
        if let Some(delivery) = self.delivery.take() {
            self.lib.deliver(self.call, delivery, status, bytes);
        }
    }
}

// ============================================================================
// Wake pipe
// ============================================================================

/// A non-blocking pipe whose read end is readable exactly while the event
/// queue is non-empty (written and drained under the queue lock).
struct WakePipe {
    read: i32,
    write: i32,
}

#[cfg(unix)]
impl WakePipe {
    fn new() -> Result<Self, String> {
        let mut fds = [0i32; 2];
        // SAFETY: `fds` is a valid 2-element array for `pipe` to fill.
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            return Err("cannot create the wake pipe".to_string());
        }
        for &fd in &fds {
            // SAFETY: `fd` was just returned by `pipe`.
            unsafe {
                let fl = libc::fcntl(fd, libc::F_GETFL);
                libc::fcntl(fd, libc::F_SETFL, fl | libc::O_NONBLOCK);
                libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
            }
        }
        Ok(Self {
            read: fds[0],
            write: fds[1],
        })
    }

    fn read_fd(&self) -> i32 {
        self.read
    }

    fn signal(&self) {
        let b = 1u8;
        // SAFETY: writes one byte from a valid buffer to our own pipe. A full pipe
        // (EAGAIN) is fine: it is already readable.
        let _ = unsafe { libc::write(self.write, (&raw const b).cast(), 1) };
    }

    fn drain(&self) {
        let mut buf = [0u8; 64];
        loop {
            // SAFETY: reads into a valid buffer from our own non-blocking pipe.
            let n = unsafe { libc::read(self.read, buf.as_mut_ptr().cast(), buf.len()) };
            if n <= 0 {
                break;
            }
        }
    }
}

#[cfg(unix)]
impl Drop for WakePipe {
    fn drop(&mut self) {
        // SAFETY: both descriptors belong to this pipe and are closed once.
        unsafe {
            libc::close(self.read);
            libc::close(self.write);
        }
    }
}

#[cfg(not(unix))]
impl WakePipe {
    fn new() -> Result<Self, String> {
        Ok(Self {
            read: -1,
            write: -1,
        })
    }
    fn read_fd(&self) -> i32 {
        self.read
    }
    fn signal(&self) {
        let _ = self.write;
    }
    fn drain(&self) {}
}
