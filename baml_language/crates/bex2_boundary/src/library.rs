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
        Arc, Condvar, Mutex, Weak,
        atomic::{AtomicBool, AtomicPtr, AtomicU64, AtomicUsize, Ordering},
    },
    thread,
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
    deadline::{
        CAUSE_CANCELLED, CAUSE_NONE, CAUSE_REFUSED, CAUSE_TIMED_OUT, CallControl, DeadlineTimer,
        Refusal,
    },
    decode::{HostCtx, decode_arguments, decode_callable_arguments},
    encode::Encoder,
    handles::{HandleTable, Origin, Pinned, visit_handles},
    hostvalue::{Pins, report_unkept, report_unkept_fn},
    program::{Program, static_str},
    scan,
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
/// The collector freed a host value (`host_fn` = its token); the host
/// counts one fewer reference to that token.
pub const EVENT_HOST_VALUE_DROPPED: u32 = 5;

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
    /// Pins of the host values in `bytes`: their dropped events wait until
    /// this event has been popped (see `hostvalue`).
    #[allow(dead_code, reason = "held only for its drop, when the event is popped")]
    pub pins: Pins,
}

impl Event {
    pub fn finished(call: u64, status: Status, bytes: Vec<u8>) -> Self {
        Self::finished_pinned(call, status, bytes, Vec::new())
    }

    pub fn finished_pinned(call: u64, status: Status, bytes: Vec<u8>, pins: Pins) -> Self {
        Self {
            call,
            kind: EVENT_FINISHED,
            status,
            bytes,
            reply: 0,
            host_fn: 0,
            pins,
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
        // The event's pins go after the lock: the last pin of a freed host
        // value posts its dropped event, which takes the lock.
        drop(q);
        drop(ev);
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
    /// Pins of the host values in `args`, held until the host has them.
    pub pins: Pins,
    /// The waiting task's slot: a queued host call whose task stopped
    /// waiting (cancelled, deadline) is dropped instead of handed over.
    slot: Arc<ReplySlot>,
}

/// How a `call_sync` (or `reply_sync`) returns.
pub enum SyncOutcome {
    /// The status, the bytes, and the pins of the host values in them (held
    /// until the bytes are copied to the host, or kept for `take`).
    Finished(Status, Vec<u8>, Pins),
    /// BAML called a host function; reply with `reply_sync`.
    HostCall(HostCallMsg),
}

/// A task waiting for a host function's result.
pub struct ReplySlot {
    task: *mut BexTask,
    generation: u32,
    /// The call the task was running when it called the host function.
    call: u64,
    /// The host call went to that call's thread in `call_sync`: it is
    /// answered with `reply_sync`, not `host_reply`.
    sync: bool,
    /// The declared result and throws types the reply is read against
    /// (static type objects), for the scan of a reply nobody reads.
    ret: *const TypeObject,
    throws: *const TypeObject,
    state: Mutex<ReplyState>,
}

impl ReplySlot {
    /// The tokens in an answer this slot accepted but nobody will read.
    fn unread_tokens(&self, program: &Program, status: u32, bytes: &[u8]) -> scan::Found {
        let ty = match status {
            0 => self.ret,
            1 => self.throws,
            _ => std::ptr::null(),
        };
        scan::reply_tokens(program, status, ty, bytes)
    }
}

#[derive(Default)]
struct ReplyState {
    /// The answer: status, bytes, and the handles in them the library
    /// pinned until the task reads them.
    result: Option<(u32, Vec<u8>, Pinned)>,
    /// The task stopped waiting (cancelled, or the deadline passed).
    abandoned: bool,
}

// SAFETY: `task` is only an id for `wake_task_from_io`, which checks the
// generation and is safe from any thread; nothing here dereferences it.
unsafe impl Send for ReplySlot {}
// SAFETY: as above; `state` is behind a mutex.
unsafe impl Sync for ReplySlot {}

impl ReplySlot {
    fn lock(&self) -> std::sync::MutexGuard<'_, ReplyState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The host's answer, when it has come.
    #[cfg_attr(not(target_arch = "aarch64"), allow(dead_code))]
    pub fn take_result(&self) -> Option<(u32, Vec<u8>, Pinned)> {
        self.lock().result.take()
    }

    /// Stores the answer and wakes the task, both under the slot's lock: the
    /// task takes the result under the same lock, so it cannot leave this
    /// wait (and start another) before the wake has landed. A wake is never
    /// left over for a later wait. Returns `false` when the task had stopped
    /// waiting: the answer was not stored, and the caller reports its tokens.
    /// `pins` (the handles in the bytes, pinned) are stored with the answer,
    /// or handed back with `Err` when it is not stored.
    fn answer(
        &self,
        runtime: &Arc<bex2_heap::Runtime>,
        status: u32,
        bytes: &[u8],
        pins: Pinned,
    ) -> Result<(), Pinned> {
        let mut st = self.lock();
        if st.abandoned {
            return Err(pins);
        }
        st.result = Some((status, bytes.to_vec(), pins));
        debug_delay(DebugPoint::ReplyWake);
        // SAFETY: the runtime and its scheduler are alive (the caller is
        // counted in `active`); the wake is generation-checked, safe from any
        // thread, and touches no BAML heap memory.
        unsafe {
            bex2_scheduler::wake_task_from_io(Arc::as_ptr(runtime), self.task, self.generation);
        }
        Ok(())
    }

    /// The declared type an answer with `status` is read against.
    fn reply_type(&self, status: u32) -> *const TypeObject {
        match status {
            0 => self.ret,
            1 => self.throws,
            _ => std::ptr::null(),
        }
    }
}

/// A result (or host call's arguments) kept for `take`, with the pins of the
/// host values in it.
type Kept = (Status, Vec<u8>, Pins);

/// Points where debug builds can sleep, to widen races in tests.
#[derive(Clone, Copy)]
pub enum DebugPoint {
    /// After a host call is posted, before the task first looks for the reply.
    Post = 0,
    /// In a reply, between storing the answer and waking the task.
    ReplyWake = 1,
    /// In `cancel` and the reply functions, once they hold their target.
    Race = 2,
    /// When a call starts decoding its arguments (after its entry was found).
    Decode = 3,
}

/// Debug builds only: sleeps the microseconds named by
/// `BAML_LIB_DEBUG_DELAY_{POST,REPLY_WAKE,RACE}_US` (read once). Tests use it
/// to widen windows reviewers found (a stray wake, `cancel` and `host_reply`
/// against shutdown) and check the library still behaves. Compiled out of
/// release builds.
#[allow(clippy::missing_const_for_fn)]
pub fn debug_delay(point: DebugPoint) {
    #[cfg(debug_assertions)]
    {
        static DELAYS: std::sync::OnceLock<[u64; 4]> = std::sync::OnceLock::new();
        let d = DELAYS.get_or_init(|| {
            let read = |name: &str| {
                std::env::var(name)
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0)
            };
            [
                read("BAML_LIB_DEBUG_DELAY_POST_US"),
                read("BAML_LIB_DEBUG_DELAY_REPLY_WAKE_US"),
                read("BAML_LIB_DEBUG_DELAY_RACE_US"),
                read("BAML_LIB_DEBUG_DELAY_DECODE_US"),
            ]
        })[point as usize];
        if d != 0 {
            thread::sleep(Duration::from_micros(d));
        }
    }
    #[cfg(not(debug_assertions))]
    let _ = point;
}

/// How a reply function ended.
#[derive(Clone, Copy)]
pub enum ReplyError {
    /// No host call waits for this reply id (unknown, answered, or its async
    /// call was cancelled).
    Unknown,
    /// The host call belongs to the other reply function: a host call that
    /// `call_sync` / `reply_sync` returned is answered with `reply_sync`, one
    /// that came as an event with `host_reply`.
    WrongFunction,
}

/// A call in flight: its cancellation state, and for a `call_sync` the slot
/// its host thread waits on (host calls of the call go there).
struct CallEntry {
    ctl: Arc<CallControl>,
    sync: Option<Arc<SyncSlot>>,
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
    result: Option<(Status, Vec<u8>, Pins)>,
    host_calls: VecDeque<HostCallMsg>,
    /// Set when shutdown ended the call: the waiter must return without
    /// touching the library, which is being freed.
    shut_down: bool,
    /// A waiting thread took the result: a second thread waiting for the
    /// same call (two `reply_sync` at once) must not wait for ever.
    done: bool,
    /// Threads blocked on the condition variable: a call that finishes before
    /// its thread waits (most sync calls) skips the notification.
    waiters: usize,
    /// The call was ended by a cancel, its deadline or a refused reply: host
    /// calls still queued belong to cancelled tasks and are not handed over.
    cut: bool,
}

/// Result slot of one `call_sync`, and the host calls it must serve. Any
/// thread may wait on it: the one in `call_sync`, or the one that later calls
/// `reply_sync` for this call (each waits here while it is inside).
struct SyncSlot {
    state: Mutex<SyncState>,
    cv: Condvar,
    /// The call's control: once a cause fired (deadline, cancel, refused
    /// reply), queued host calls belong to cancelled tasks.
    ctl: Arc<CallControl>,
}

impl SyncSlot {
    fn lock(&self) -> std::sync::MutexGuard<'_, SyncState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn fill(&self, status: Status, bytes: Vec<u8>, pins: Pins, cut: bool) {
        let mut st = self.lock();
        st.result = Some((status, bytes, pins));
        st.cut = cut;
        let wake = st.waiters != 0;
        drop(st);
        if wake {
            self.cv.notify_all();
        }
    }

    fn push_host_call(&self, msg: HostCallMsg) {
        let mut st = self.lock();
        st.host_calls.push_back(msg);
        let wake = st.waiters != 0;
        drop(st);
        if wake {
            self.cv.notify_all();
        }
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
    /// Calls in flight: an async call until it finishes, a `call_sync` until
    /// its thread has taken the result. Host calls of a sync call go to its
    /// slot; `cancel` and refused host replies find the call's control here.
    running: Mutex<HashMap<u64, CallEntry>>,
    deadlines: Arc<DeadlineTimer>,
    events: Arc<EventSink>,
    /// Host-function calls waiting for an answer: reply id → slot.
    replies: Mutex<HashMap<u64, Arc<ReplySlot>>>,
    runtime: Arc<bex2_heap::Runtime>,
    /// Results of `call_sync` that did not fit the caller's buffer.
    kept: Mutex<HashMap<u64, Kept>>,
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
    /// Set just before `stop` frees the scheduler: debug builds check that
    /// nothing uses it afterwards (a caller not counted in `active`).
    sched_gone: AtomicBool,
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
        // Ids carry this init's number (taken below once nothing can fail;
        // inits are serialized, so it is the current count plus one).
        let handles = Box::new(HandleTable::new(GENERATION.load(Ordering::Relaxed) + 1));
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
            running: Mutex::new(HashMap::new()),
            deadlines,
            events: Arc::new(EventSink {
                events: Mutex::new(VecDeque::new()),
                wake,
            }),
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
            sched_gone: AtomicBool::new(false),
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
        debug_assert!(
            !self.sched_gone.load(Ordering::SeqCst),
            "the scheduler was used after `stop` freed it"
        );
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
        self.sched_gone.store(true, Ordering::SeqCst);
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
            "deadlines": self.deadlines.armed(),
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
        // A call refused here has a call id: its argument tokens are
        // reported, since it never decodes them.
        let Some(_active) = self.enter() else {
            self.report_unread_args(call, target_kind, target, args);
            self.events.push(Event::finished(
                call,
                Status::Refused,
                b"the library is shutting down".to_vec(),
            ));
            return call;
        };
        let target_id = target;
        let target = match self
            .resolve(target_kind, target, timeout_ms)
            .and_then(|t| self.admit().map(|()| t))
        {
            Ok(t) => t,
            Err(why) => {
                self.report_unread_args(call, target_kind, target_id, args);
                self.events
                    .push(Event::finished(call, Status::Refused, why.into_bytes()));
                return call;
            }
        };
        let (ctl, token) = CallControl::new(timeout_ms != 0);
        if timeout_ms != 0
            && let Err(why) = self.deadlines.arm(&ctl, Duration::from_millis(timeout_ms))
        {
            self.in_flight.fetch_sub(1, Ordering::AcqRel);
            self.report_unread_args(call, target_kind, target_id, args);
            self.events
                .push(Event::finished(call, Status::Refused, why.into_bytes()));
            return call;
        }
        self.running.lock().unwrap().insert(
            call,
            CallEntry {
                ctl: Arc::clone(&ctl),
                sync: None,
            },
        );
        let accepted_sig = self.accepted_sig(&target);
        // Decoded later on a worker: pin the handles in the arguments.
        let pinned = self.pin_call(&target, accepted_sig, Some(args));
        let req = Box::new(Request {
            lib: Arc::clone(self),
            call,
            target,
            callable: None,
            args: args.to_vec(),
            delivery: Some(Delivery::Queue),
            ctl,
            args_read: false,
            accepted_sig,
            pinned,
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
            self.report_unread_args(call, target_kind, target, args);
            return (
                call,
                SyncOutcome::Finished(
                    Status::Refused,
                    b"the library is shutting down".to_vec(),
                    Vec::new(),
                ),
            );
        };
        let target_id = target;
        let target = match self
            .resolve(target_kind, target, timeout_ms)
            .and_then(|t| self.admit().map(|()| t))
        {
            Ok(t) => t,
            Err(why) => {
                self.report_unread_args(call, target_kind, target_id, args);
                return (
                    call,
                    SyncOutcome::Finished(Status::Refused, why.into_bytes(), Vec::new()),
                );
            }
        };
        let (ctl, token) = CallControl::new(timeout_ms != 0);
        let slot = Arc::new(SyncSlot {
            state: Mutex::new(SyncState::default()),
            cv: Condvar::new(),
            ctl: Arc::clone(&ctl),
        });
        if timeout_ms != 0
            && let Err(why) = self.deadlines.arm(&ctl, Duration::from_millis(timeout_ms))
        {
            self.in_flight.fetch_sub(1, Ordering::AcqRel);
            self.report_unread_args(call, target_kind, target_id, args);
            return (
                call,
                SyncOutcome::Finished(Status::Refused, why.into_bytes(), Vec::new()),
            );
        }
        // One insertion, as before: the entry routes the call's host calls to
        // this thread and lets a refused host reply end the call.
        self.running.lock().unwrap().insert(
            call,
            CallEntry {
                ctl: Arc::clone(&ctl),
                sync: Some(Arc::clone(&slot)),
            },
        );
        let accepted_sig = self.accepted_sig(&target);
        // The arguments are decoded before `call_sync` returns: only the
        // target is pinned (another thread may release it meanwhile).
        let pinned = self.pin_call(&target, accepted_sig, None);
        let req = Box::new(Request {
            lib: Arc::clone(self),
            call,
            target,
            callable: None,
            args: args.to_vec(),
            delivery: Some(Delivery::Waiter(Arc::clone(&slot))),
            ctl,
            args_read: false,
            accepted_sig,
            pinned,
        });
        self.start_sync(req, token);
        drop(active);
        (call, self.wait_sync(call, &slot))
    }

    /// Waits on the calling thread until the sync call finishes or needs a
    /// host function, whichever comes first (host calls first: they hold a
    /// task).
    fn wait_sync(&self, call: u64, slot: &Arc<SyncSlot>) -> SyncOutcome {
        let mut st = slot.lock();
        loop {
            if st.shut_down {
                let (status, bytes, pins) =
                    st.result
                        .take()
                        .unwrap_or((Status::Cancelled, Vec::new(), Vec::new()));
                return SyncOutcome::Finished(status, bytes, pins);
            }
            if let Some(msg) = self.next_host_call(slot, &mut st) {
                return SyncOutcome::HostCall(msg);
            }
            if let Some((status, bytes, pins)) = st.result.take() {
                drop(st);
                // Stop routing host calls here, then serve any that slipped in
                // (they are pushed under the `running` lock).
                let entry = self.running.lock().unwrap().remove(&call);
                let mut st = slot.lock();
                if let Some(msg) = self.next_host_call(slot, &mut st) {
                    st.result = Some((status, bytes, pins));
                    drop(st);
                    if let Some(entry) = entry {
                        self.running.lock().unwrap().insert(call, entry);
                    }
                    return SyncOutcome::HostCall(msg);
                }
                st.done = true;
                let wake = st.waiters != 0;
                drop(st);
                if wake {
                    slot.cv.notify_all();
                }
                return SyncOutcome::Finished(status, bytes, pins);
            }
            if st.done {
                return SyncOutcome::Finished(
                    Status::Refused,
                    b"another thread waiting for this call took its result".to_vec(),
                    Vec::new(),
                );
            }
            st.waiters += 1;
            st = slot
                .cv
                .wait(st)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            st.waiters -= 1;
        }
    }

    /// The next queued host call whose task still waits. One whose task
    /// stopped waiting, or any once the call was ended by its deadline (or a
    /// cancel or refused reply: its tasks are cancelled), is never handed to
    /// the host: it is forgotten, and the call's end is returned instead.
    fn next_host_call(&self, slot: &SyncSlot, st: &mut SyncState) -> Option<HostCallMsg> {
        while let Some(msg) = st.host_calls.pop_front() {
            // The cause, not the result: the deadline may have fired while
            // the call's tasks have not yet run to notice it.
            let cut = st.cut || slot.ctl.cause() != CAUSE_NONE;
            if !cut && !msg.slot.lock().abandoned {
                return Some(msg);
            }
            // Lock order: a slot, then `replies` (nothing takes them the other way).
            self.replies.lock().unwrap().remove(&msg.reply);
        }
        None
    }

    /// Answers a host call that came as an event (any thread).
    pub fn host_reply(&self, reply: u64, status: u32, bytes: &[u8]) -> Result<(), ReplyError> {
        // Counted: the wake below uses the scheduler, which `stop` frees.
        let Some(_active) = self.enter() else {
            return Err(ReplyError::Unknown);
        };
        let slot = self.take_reply(reply, false)?;
        debug_delay(DebugPoint::Race);
        let pins = self.pin_reply_handles(&slot, status, bytes);
        if let Err(pins) = slot.answer(&self.runtime, status, bytes, pins) {
            // Accepted, but the task stopped waiting: nothing will read it.
            self.handles.unpin(&pins);
            self.report_tokens(slot.unread_tokens(&self.program, status, bytes), slot.call);
        }
        Ok(())
    }

    /// Pins the handles in a host reply (when its declared type can hold
    /// one), so the host may release them as soon as the reply function
    /// returns: the task reads the reply later. Panic and host-error replies
    /// hold none the library takes.
    fn pin_reply_handles(&self, slot: &ReplySlot, status: u32, bytes: &[u8]) -> Pinned {
        if status > 1 || !self.program.carries_handles(slot.reply_type(status)) {
            return Pinned::default();
        }
        let found = scan::reply_tokens(&self.program, status, slot.reply_type(status), bytes);
        self.handles.pin(found.handles)
    }

    /// Pins the handles a call names outside its decoded result: those in
    /// the arguments of an async call (when its types can hold one; the call
    /// decodes them later, on a worker), and a function value target (the
    /// library resolves it later, on a worker or after a wait), so the host
    /// may release them once the call function returned. One pin for both:
    /// the call reads them as bytes accepted at that moment. Given back once
    /// the arguments are decoded or dropped.
    fn pin_call(
        &self,
        target: &Target,
        accepted_sig: Option<&FnSig>,
        args: Option<&[u8]>,
    ) -> Pinned {
        let mut ids = args.map_or_else(Vec::new, |args| {
            self.arg_handles(target, accepted_sig, args)
        });
        if let Target::Callable(h) = target {
            ids.push(*h);
        }
        self.handles.pin(ids)
    }

    /// The handles in the arguments of a call (when its types can hold one).
    fn arg_handles(&self, target: &Target, accepted_sig: Option<&FnSig>, args: &[u8]) -> Vec<u64> {
        let found = match target {
            Target::Export(_, id) if self.program.args_carry_handles(*id) => {
                scan::export_arg_tokens(&self.program, *id, args)
            }
            Target::Callable(_) => {
                let params = accepted_sig.map(crate::program::sig_params);
                if params.is_some_and(|ps| !ps.iter().any(|&p| self.program.carries_handles(p))) {
                    return Vec::new();
                }
                scan::callable_arg_tokens(&self.program, params, args)
            }
            Target::Export(..) => return Vec::new(),
        };
        found.handles
    }

    /// Reports what a scan found in bytes the library accepted and will not
    /// decode: each token as `HOST_VALUE_DROPPED`, each host function id as
    /// `HOST_FN_DROPPED`, for `call`.
    fn report_tokens(&self, found: scan::Found, call: u64) {
        for t in found.tokens {
            report_unkept(&self.events, t, call);
        }
        for id in found.fns {
            report_unkept_fn(&self.events, id, call);
        }
    }

    /// The signature a call through a function value is accepted under (the
    /// one its handle carries now); null for an exported function.
    fn accepted_sig(&self, target: &Target) -> Option<&'static FnSig> {
        match target {
            // SAFETY: a non-null signature is static `.rodata`.
            Target::Callable(h) => self
                .handles
                .origin(*h)
                .and_then(|o| unsafe { o.sig.as_ref() }),
            Target::Export(..) => None,
        }
    }

    /// Reports the tokens in the argument bytes of a call that got a call id
    /// but whose arguments are never decoded (refused before it started,
    /// cancelled or timed out first, shut down). An unknown function id or
    /// target kind has no known layout: nothing is reported.
    fn report_unread_args(&self, call: u64, target_kind: u32, target: u64, args: &[u8]) {
        let tokens = match target_kind {
            TARGET_EXPORT => u32::try_from(target)
                .map(|id| scan::export_arg_tokens(&self.program, id, args))
                .unwrap_or_default(),
            TARGET_CALLABLE => {
                // The declared parameter types of the function value, when the
                // handle still names one with a known signature.
                // SAFETY: a non-null signature is static `.rodata`.
                let sig = self
                    .handles
                    .origin(target)
                    .and_then(|o| unsafe { o.sig.as_ref() });
                scan::callable_arg_tokens(&self.program, sig.map(crate::program::sig_params), args)
            }
            _ => scan::Found::default(),
        };
        self.report_tokens(tokens, call);
    }

    /// Answers a host call that `call_sync` or `reply_sync` returned, then
    /// waits on the calling thread for that call again.
    pub fn reply_sync(
        &self,
        reply: u64,
        status: u32,
        bytes: &[u8],
    ) -> Result<(u64, SyncOutcome), ReplyError> {
        let slot = {
            let Some(_active) = self.enter() else {
                return Err(ReplyError::Unknown);
            };
            let slot = self.take_reply(reply, true)?;
            // The call this thread then waits for must still be known before
            // the answer is delivered: otherwise nothing is delivered (the
            // reply stays answerable) and the host is told UNKNOWN_REPLY,
            // which keeps "OK means the bytes were accepted" true.
            let known = self
                .running
                .lock()
                .unwrap()
                .get(&slot.call)
                .is_some_and(|e| e.sync.is_some());
            if !known {
                self.replies.lock().unwrap().insert(reply, slot);
                return Err(ReplyError::Unknown);
            }
            // Arguments `call_sync` kept for `take` (too big for the buffer)
            // are not needed once the host call is answered.
            let forgotten = self.kept.lock().unwrap().remove(&reply);
            drop(forgotten);
            // After a cancel or a passed deadline nobody waits for the answer;
            // the call's end is still collected below, and the answer's
            // tokens are reported.
            let pins = self.pin_reply_handles(&slot, status, bytes);
            let delivered = match slot.answer(&self.runtime, status, bytes, pins) {
                Ok(()) => true,
                Err(pins) => {
                    self.handles.unpin(&pins);
                    false
                }
            };
            (slot, delivered)
        };
        let (slot, delivered) = slot;
        // Not counted while waiting (as in `call_sync`): `stop` ends the wait.
        let sync = {
            let running = self.running.lock().unwrap();
            running.get(&slot.call).and_then(|e| e.sync.clone())
        };
        let Some(sync) = sync else {
            return Err(ReplyError::Unknown);
        };
        if !delivered {
            self.report_tokens(slot.unread_tokens(&self.program, status, bytes), slot.call);
        }
        Ok((slot.call, self.wait_sync(slot.call, &sync)))
    }

    /// Removes reply `reply` if it belongs to the reply function asking
    /// (`sync`: `reply_sync`).
    fn take_reply(&self, reply: u64, sync: bool) -> Result<Arc<ReplySlot>, ReplyError> {
        let mut replies = self.replies.lock().unwrap();
        match replies.get(&reply) {
            None => Err(ReplyError::Unknown),
            Some(s) if s.sync != sync => Err(ReplyError::WrongFunction),
            Some(_) => Ok(replies.remove(&reply).expect("present")),
        }
    }

    /// Registers a task waiting for a host function (on the task's worker)
    /// and posts the host call for `call`, the call the task is running: to
    /// that call's thread when it is a `call_sync` whose result the thread
    /// has not taken yet, else as an event carrying `call` (which may be a
    /// call that already returned: tasks outlive the call that started them).
    #[cfg_attr(not(target_arch = "aarch64"), allow(dead_code))]
    #[allow(
        clippy::too_many_arguments,
        reason = "the waiting task, the host call, and what its reply is read against"
    )]
    pub fn post_host_call(
        &self,
        task: *mut BexTask,
        generation: u32,
        call: u64,
        host_fn: u64,
        args: Vec<u8>,
        pins: Pins,
        (ret, throws): (*const TypeObject, *const TypeObject),
    ) -> Arc<ReplySlot> {
        let reply = self.new_call_id();
        let running = self.running.lock().unwrap();
        let sync = running.get(&call).and_then(|e| e.sync.clone());
        let slot = Arc::new(ReplySlot {
            task,
            generation,
            call,
            sync: sync.is_some(),
            ret,
            throws,
            state: Mutex::new(ReplyState::default()),
        });
        self.replies
            .lock()
            .unwrap()
            .insert(reply, Arc::clone(&slot));
        let msg = HostCallMsg {
            reply,
            host_fn,
            args,
            pins,
            slot: Arc::clone(&slot),
        };
        if let Some(sync) = sync {
            // Under the `running` lock: `wait_sync` removes the entry under it
            // before its last look at the slot.
            sync.push_host_call(msg);
            return slot;
        }
        drop(running);
        self.events.push(Event {
            call,
            kind: EVENT_HOST_CALL,
            status: Status::Returned,
            bytes: msg.args,
            reply: msg.reply,
            host_fn: msg.host_fn,
            pins: msg.pins,
        });
        slot
    }

    /// The task stopped waiting for `slot` (cancelled, or the deadline
    /// passed). An event's reply is forgotten: a late `host_reply` gets
    /// `UNKNOWN_REPLY`. A sync call's reply stays, marked, so the host's
    /// `reply_sync` for it still returns the call's end (`TimedOut`, ...)
    /// and frees it.
    #[cfg_attr(not(target_arch = "aarch64"), allow(dead_code))]
    pub fn abandon_reply(&self, slot: &Arc<ReplySlot>) {
        let unread = {
            let mut st = slot.lock();
            st.abandoned = true;
            st.result.take()
        };
        // An answer stored as the cancel landed: accepted, never read.
        if let Some((status, bytes, pins)) = unread {
            self.handles.unpin(&pins);
            self.report_tokens(slot.unread_tokens(&self.program, status, &bytes), slot.call);
        }
        if !slot.sync {
            self.replies
                .lock()
                .unwrap()
                .retain(|_, s| !Arc::ptr_eq(s, slot));
        }
    }

    /// Ends the call that `task` runs, on the path a cancel takes: as
    /// Panicked with `baml.panics.HostContractViolation` for a host reply the
    /// library cannot accept (`why.violation`), else as Refused. When that
    /// call has already finished, only `task` is cancelled. On the task's worker.
    #[cfg_attr(not(target_arch = "aarch64"), allow(dead_code))]
    pub fn refuse_running_call(&self, task: *mut BexTask, why: Refusal) {
        // SAFETY: the running task's slot (we are on its worker).
        let (call, own) = unsafe { ((*task).call_tag, (*task).cancel_token.clone()) };
        let ctl = self
            .running
            .lock()
            .unwrap()
            .get(&call)
            .map(|e| Arc::clone(&e.ctl));
        match ctl {
            Some(ctl) => ctl.refuse(self.sched(), why),
            None => {
                if let Some(tok) = own {
                    self.sched().fire_cancel_token(&tok);
                }
            }
        }
    }

    /// Whether call `call` was ended by a refused host reply.
    #[cfg_attr(not(target_arch = "aarch64"), allow(dead_code))]
    pub fn call_refused(&self, call: u64) -> bool {
        self.running
            .lock()
            .unwrap()
            .get(&call)
            .is_some_and(|e| e.ctl.cause() == CAUSE_REFUSED)
    }

    /// The event queue, for drop notices of values made from host bytes.
    #[cfg_attr(not(target_arch = "aarch64"), allow(dead_code))]
    pub fn events_sink(&self) -> Arc<EventSink> {
        Arc::clone(&self.events)
    }

    /// A `baml.panics.Cancelled` value, as a cancelled wait raises it.
    #[cfg_attr(not(target_arch = "aarch64"), allow(dead_code))]
    pub fn alloc_cancelled(&self, worker: &mut OSWorker) -> Value {
        self.sched().alloc_cancelled_exception(worker)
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
        // Counted: the token wakes tasks through the scheduler, which `stop` frees.
        let Some(_active) = self.enter() else {
            return false;
        };
        debug_delay(DebugPoint::Race);
        let running = self.running.lock().unwrap();
        match running.get(&call) {
            Some(CallEntry { ctl, sync: None }) => {
                ctl.cancel(self.sched());
                true
            }
            _ => false,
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
    pub fn keep(&self, call: u64, status: Status, bytes: Vec<u8>, pins: Pins) {
        let old = self
            .kept
            .lock()
            .unwrap()
            .insert(call, (status, bytes, pins));
        drop(old);
    }

    /// Copies a kept result into `out` and forgets it, or returns the needed
    /// length (keeping it) when `out` is too small. `None`: unknown call.
    pub fn take(&self, call: u64, out: &mut [u8]) -> Option<Result<usize, usize>> {
        let mut kept = self.kept.lock().unwrap();
        let (_, bytes, _) = kept.get(&call)?;
        if bytes.len() > out.len() {
            return Some(Err(bytes.len()));
        }
        let n = bytes.len();
        out[..n].copy_from_slice(bytes);
        let taken = kept.remove(&call);
        // Its pins go after the lock (see `hostvalue`).
        drop(kept);
        drop(taken);
        Some(Ok(n))
    }

    /// Pops the next event when its bytes fit `out`. `Ok(None)`: no event.
    /// `Err(header)`: too small; the event stays queued.
    pub fn next_event(&self, out: &mut [u8]) -> Result<Option<EventHeader>, EventHeader> {
        self.events.next(out)
    }

    /// Routes a finished call's result to its waiter or the event queue.
    fn deliver(
        &self,
        call: u64,
        ctl: &CallControl,
        delivery: Delivery,
        status: Status,
        bytes: Vec<u8>,
        pins: Pins,
    ) {
        self.in_flight.fetch_sub(1, Ordering::AcqRel);
        // The call is over: its deadline entry goes now, not when it is due.
        self.deadlines.disarm(ctl);
        match delivery {
            Delivery::Waiter(slot) => slot.fill(status, bytes, pins, ctl.cause() != CAUSE_NONE),
            Delivery::Queue => {
                self.running.lock().unwrap().remove(&call);
                self.events
                    .push(Event::finished_pinned(call, status, bytes, pins));
            }
        }
    }

    /// Status and bytes of a finished task (see `Status` for the rules).
    ///
    /// # Safety
    /// Runs on a `RUNNING_BAML` worker outside any task; `task` is the call's
    /// live slot, whose values stay rooted while this runs (it does not allocate).
    #[allow(
        clippy::too_many_arguments,
        reason = "the task, how to read its result, and where the pins go"
    )]
    unsafe fn outcome(
        &self,
        worker: &mut OSWorker,
        task: *mut BexTask,
        declared: Declared,
        origin: Origin,
        cause: u8,
        ctl: &CallControl,
        pins: &mut Pins,
    ) -> (Status, Vec<u8>) {
        // SAFETY: live task slot.
        let t = unsafe { &*task };
        // The status says what ended the call. A refused host reply ends it
        // whatever its code did after. A cancel or deadline ends it only when
        // the cancellation it raised where the code waited ended the task
        // (when both fired, the first decides); a task that ran to its end,
        // computing without waiting or catching the cancellation, reports
        // its value, as today's back end does.
        let ended_by_cause = cause == CAUSE_REFUSED
            || (cause != CAUSE_NONE
                && t.has_exception != 0
                && self.sched().is_cancelled_exception(t.thrown_value));
        if ended_by_cause && let Some(end) = ended_by(&self.program, cause, ctl) {
            return end;
        }
        let mut enc = Encoder::new(&self.program, &self.handles, worker).with_origin(origin);
        if t.has_exception == 0 {
            // SAFETY: `boot_out` is the rooted result; encoding does not allocate
            // (a null type means the self-describing form).
            let r = if declared.self_describing {
                // SAFETY: as above.
                unsafe { enc.encode_dynamic_as(t.boot_out, declared.ret, 0) }
            } else {
                // SAFETY: as above.
                unsafe { enc.encode(t.boot_out, declared.ret, 0) }
            };
            return match r {
                Ok(()) => {
                    *pins = std::mem::take(&mut enc.pins);
                    (Status::Returned, enc.out)
                }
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
        // A thrown value against the declared throws type (a union names its
        // member); a panic is no value of it.
        let throws = if status == Status::Threw {
            declared.throws
        } else {
            std::ptr::null()
        };
        match unsafe { enc.encode_dynamic_as(e, throws, 0) } {
            Ok(()) => {
                *pins = std::mem::take(&mut enc.pins);
                (status, enc.out)
            }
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

/// What a finished call's result and thrown value are declared as.
#[derive(Clone, Copy)]
struct Declared {
    ret: *const TypeObject,
    /// The result crosses self-describing (a call through a function value),
    /// read against `ret`; else in the typed form of `ret`.
    self_describing: bool,
    throws: *const TypeObject,
}

/// The status of a call that a cause ended (cancel, deadline, refused host
/// reply), whatever its task did afterwards.
fn ended_by(program: &Program, cause: u8, ctl: &CallControl) -> Option<(Status, Vec<u8>)> {
    match cause {
        CAUSE_CANCELLED => Some((Status::Cancelled, Vec::new())),
        CAUSE_TIMED_OUT => Some((Status::TimedOut, Vec::new())),
        CAUSE_REFUSED => {
            let r = ctl.refusal();
            match r
                .violation
                .then(|| contract_violation(program, &r))
                .flatten()
            {
                Some(bytes) => Some((Status::Panicked, bytes)),
                None => Some((Status::Refused, r.message.into_bytes())),
            }
        }
        _ => None,
    }
}

/// `baml.panics.HostContractViolation { message, class_name?, language? }`,
/// self-describing (tag 10 when listed, else tag 13), or `None` when the
/// program has no such class (or it is not shaped as expected).
fn contract_violation(program: &Program, r: &Refusal) -> Option<Vec<u8>> {
    use crate::format::{Writer, dyn_tag};
    let class = program.contract_violation;
    if class.is_null() {
        return None;
    }
    // SAFETY: a static class object of the program.
    let fields = crate::program::class_fields(unsafe { &*class });
    let value = |name: &str| -> Option<Option<&str>> {
        match name {
            "message" => Some(Some(r.message.as_str())),
            "class_name" => Some(r.class_name.as_deref()),
            "language" => Some(r.language.as_deref()),
            _ => None,
        }
    };
    let mut out = Vec::with_capacity(64 + r.message.len());
    let listed = program.type_id_of(class);
    match listed {
        Some(id) => {
            out.put_u8(dyn_tag::INSTANCE);
            out.put_u32(id);
        }
        None => {
            out.put_u8(dyn_tag::UNLISTED_INSTANCE);
            out.put_blob(program.qualified_name(class).as_bytes())
                .ok()?;
            out.put_count(fields.len()).ok()?;
        }
    }
    for fd in fields {
        // SAFETY: static field name and type.
        let (name, ty) = unsafe { (static_str(fd.name_ptr, fd.name_len), &*fd.ty) };
        let v = value(name)?;
        let optional = ty.kind == bex2_heap_types::object::TypeKind::Optional;
        if listed.is_some() {
            // Typed form: `string`, or `string?` (a presence byte).
            match (optional, v) {
                (false, Some(s)) => out.put_blob(s.as_bytes()).ok()?,
                (true, None) => out.put_u8(0),
                (true, Some(s)) => {
                    out.put_u8(1);
                    out.put_blob(s.as_bytes()).ok()?;
                }
                (false, None) => return None,
            }
        } else {
            out.put_blob(name.as_bytes()).ok()?;
            match v {
                Some(s) => {
                    out.put_u8(dyn_tag::STRING);
                    out.put_blob(s.as_bytes()).ok()?;
                }
                None => out.put_u8(dyn_tag::NULL),
            }
        }
    }
    Some(out)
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
    /// Pins of the host values in `bytes` (see `hostvalue`).
    pins: Pins,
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
            pins: Vec::new(),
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
    // The report holds the pins of the host values in it until it is posted
    // (or forgotten): their dropped events come after it, even when the
    // collector frees a value in the same collection as the future, or
    // earlier (see `hostvalue`).
    let pins = if status == Status::Refused {
        Vec::new()
    } else {
        std::mem::take(&mut enc.pins)
    };
    let note = Box::into_raw(Box::new(UnhandledNote {
        sink: Arc::downgrade(&lib.events),
        call,
        status,
        bytes,
        pins,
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
    let note = *note;
    if let Some(sink) = note.sink.upgrade() {
        sink.push(Event {
            call: note.call,
            kind: EVENT_UNHANDLED,
            status: note.status,
            bytes: note.bytes,
            reply: 0,
            host_fn: 0,
            pins: note.pins,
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
    /// The arguments were decoded (or their tokens reported): a call that
    /// ends without decoding them reports their tokens instead.
    args_read: bool,
    /// For a call through a function value: the signature its handle had
    /// when the call was accepted, which the arguments are scanned against
    /// if they are never decoded (the handle may be released meanwhile).
    accepted_sig: Option<&'static FnSig>,
    /// Handles pinned when the call was accepted (those in the arguments,
    /// and a function value target), given back once the arguments are
    /// decoded (the target then resolved) or dropped; and when the call was
    /// accepted, which the target and arguments are read as of.
    pinned: Pinned,
}

impl Request {
    /// Reports the tokens in the arguments if they were never decoded (the
    /// call was cancelled, timed out or refused before it started, or shut
    /// down): the host's count for them balances (see `scan`).
    fn settle_args(&mut self) {
        let pinned = std::mem::take(&mut self.pinned);
        self.lib.handles.unpin(&pinned);
        if std::mem::replace(&mut self.args_read, true) {
            return;
        }
        match self.target {
            Target::Export(_, id) => {
                self.lib
                    .report_unread_args(self.call, TARGET_EXPORT, u64::from(id), &self.args);
            }
            Target::Callable(_) => {
                let params = self.accepted_sig.map(crate::program::sig_params);
                let found = scan::callable_arg_tokens(&self.lib.program, params, &self.args);
                self.lib.report_tokens(found, self.call);
            }
        }
    }
}

impl Drop for Request {
    fn drop(&mut self) {
        self.settle_args();
        let Some(delivery) = self.delivery.take() else {
            return;
        };
        if self.lib.stopped.load(Ordering::SeqCst) {
            // Shutdown: only a blocked `call_sync` thread hears about it.
            if let Delivery::Waiter(slot) = delivery {
                slot.lock().shut_down = true;
                slot.fill(Status::Cancelled, Vec::new(), Vec::new(), true);
            }
            return;
        }
        self.lib.deliver(
            self.call,
            &self.ctl,
            delivery,
            Status::Refused,
            b"the library failed while running this call".to_vec(),
            Vec::new(),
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
            .get_with_origin(handle, self.pinned.at)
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
        // Once decoding starts, the decoder reports the tokens it reads, or
        // those it cannot keep (also on a Rust panic, as it unwinds). A call
        // that stops before (its handle released meanwhile) leaves them to
        // `settle_args`.
        let mut started = false;
        debug_delay(DebugPoint::Decode);
        let (mark, ext_mark) = (worker.root_mark(), worker.external_root_mark());
        let (lib, bytes, layout) = (&*self.lib, &self.args, self.callable);
        let host = HostCtx {
            sink: Arc::clone(&self.lib.events),
            call: self.call,
            at: self.pinned.at,
        };
        let target = match self.target {
            Target::Export(_, id) => Ok(id),
            Target::Callable(h) => Err(h),
        };
        // SAFETY: the scheduler passes `argc` GC-scanned slots and calls this on a
        // RUNNING_BAML worker outside any task.
        let decoded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
            match (target, layout) {
                (Ok(func), _) => {
                    started = true;
                    decode_arguments(
                        &lib.program,
                        &lib.handles,
                        &host,
                        &mut *worker,
                        func,
                        bytes,
                        args,
                    )
                }
                (Err(handle), Some(layout)) => {
                    let mut skip = 0;
                    if layout.closure || layout.bound {
                        let v = lib
                            .handles
                            .get(handle, host.at)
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
                    started = true;
                    decode_callable_arguments(
                        &lib.program,
                        &lib.handles,
                        &host,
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
        self.args_read = started;
        // Decoded or refused: the values are in the call's argument slots
        // (or gone), so the pins go.
        let pinned = std::mem::take(&mut self.pinned);
        self.lib.handles.unpin(&pinned);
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
            self.lib.running.lock().unwrap().remove(&self.call);
        }
        let cause = self.ctl.cause();
        // Arguments never decoded (cancelled, timed out or refused first).
        self.settle_args();
        let mut pins = Vec::new();
        let (status, bytes) = match outcome {
            ServiceOutcome::Refused(why) => ended_by(&self.lib.program, cause, &self.ctl)
                .unwrap_or((Status::Refused, why.into_bytes())),
            ServiceOutcome::Completed => {
                // An exported function's result is typed; a function value's
                // is self-describing. Both thrown values are self-describing,
                // read against the declared throws type.
                let declared = match (&self.target, self.callable) {
                    (&Target::Export(f, id), _) => Declared {
                        ret: f.return_ty,
                        self_describing: false,
                        throws: self.lib.program.info(id).throws,
                    },
                    (&Target::Callable(_), Some(layout)) => Declared {
                        ret: layout.sig.ret,
                        self_describing: true,
                        throws: layout.sig.throws,
                    },
                    (&Target::Callable(_), None) => Declared {
                        ret: std::ptr::null(),
                        self_describing: true,
                        throws: std::ptr::null(),
                    },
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
                unsafe {
                    self.lib
                        .outcome(worker, task, declared, origin, cause, &self.ctl, &mut pins)
                }
            }
        };
        if let Some(delivery) = self.delivery.take() {
            self.lib
                .deliver(self.call, &self.ctl, delivery, status, bytes, pins);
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
