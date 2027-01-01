//! The library's state: calls in flight, admission, deadlines, the event
//! queue and its wake pipe, sync slots, host-call routing, kept results,
//! shutdown.
//!
//! It calls the inner half only through `decode::decode_arguments`,
//! `encode::{Encoder, classify_thrown}`, `handles::HandleTable` (pins),
//! `scan` (tokens of bytes nobody decodes), `program::Program`, `describe`,
//! `hostfn` and the runtime only through `engine`.
//!
//! The rules it keeps (README "Results", `baml_lib.h`):
//!
//! - **The status says what ended the call.** A call whose code ran to its
//!   end reports its value, whatever cancel or deadline fired meanwhile
//!   (cancellation acts only where code waits). `Cancelled` and `TimedOut` mean
//!   the cancellation the cancel or the deadline raised ended it; the first
//!   cause decides.
//! - **Admission.** At most `max_calls` calls in flight (16,384 by default);
//!   one over the cap ends Refused. Tasks a call spawns are not counted.
//! - **A call that got an id always ends**, with an event (async) or the
//!   sync slot, unless shutdown abandons it (async: no event; sync: the
//!   blocked thread gets Cancelled).
//! - **Sync calls**: host calls of the call's code come back to the thread
//!   in `call_sync` / `reply_sync` until it has taken the result; the call's
//!   end is kept until then (a deadline during an unanswered host call is
//!   returned by the late `reply_sync`); host calls still queued when a
//!   cause ended the call are dropped, never handed over.
//! - **Shutdown** refuses new calls at once, waits until no thread is
//!   admitting a call or running one inline (a computing sync call ends
//!   first), stops the workers (a computing task runs until it parks or
//!   ends), then ends every sync call still waiting with Cancelled.

use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc, Condvar, Mutex, Weak,
        atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};

use bex2_embed::{
    call::TrampolineFn,
    heap::{Value, Worker},
    roots::RootsRegistration,
    sysops::{HostSysops, SysopPolicyTable},
    task::cancel_token_of,
};

pub use crate::engine::{CAUSE_CANCELLED, CAUSE_NONE, CAUSE_REFUSED, CAUSE_TIMED_OUT};
use crate::{
    deadline::DeadlineTimer,
    decode::{Inputs, decode_arguments, decode_callable_arguments},
    describe,
    encode::{Encoder, ThrownKind, classify_thrown, contract_violation, handle_kind_of_value},
    engine::{CallBody, CallCtl, Cx, Engine, Outcome, ProgramTables, Refusal},
    format::handle_kind,
    handles::{CapturedHandles, HandleTable},
    hostfn::{HostRegistry, HostSink, ReplySlot, Violation},
    hostvalue::{CallHostValues, DropSink, HostValueHold, install_drop_sink},
    manifest::Manifest,
    program::{FuncId, Program, Ty},
    realized_types::RealizedTypeInterner,
    scan,
    sysops::BoundarySysopHost,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Status {
    /// The function returned; bytes = the result in the typed form.
    Returned = 0,
    /// The function threw; bytes = the thrown value, self-describing.
    Threw = 1,
    /// The function panicked; bytes = the panic value, self-describing.
    Panicked = 2,
    /// `baml.sys.exit(code)`; bytes = the code as `i64`.
    Exited = 3,
    /// The host cancelled the call (or shutdown ended a waiting sync call).
    Cancelled = 4,
    /// The call's deadline passed.
    TimedOut = 5,
    /// The library did not run the call, or could not copy its result;
    /// bytes = a UTF-8 message.
    Refused = 6,
}

pub const TARGET_EXPORT: u32 = 0;
pub const TARGET_CALLABLE: u32 = 1;
/// OR-ed into a target kind: the argument bytes start with an options block
/// (README, "Call options").
pub const TARGET_OPTIONS: u32 = 0x100;
/// Option bit 0: cancel tokens (`u32` count, then that many `u64` handles).
pub const OPTION_CANCEL_TOKENS: u32 = 1;
/// Option bits this library knows.
const KNOWN_OPTIONS: u32 = OPTION_CANCEL_TOKENS;

/// `describe`'s `"capabilities"`: what this library supports beyond the base format.
pub const CAPABILITIES: &[&str] = &[
    "instantiate",
    "call_options",
    "sysops",
    "handles",
    "realized_type_pb",
];

/// Splits [`TARGET_OPTIONS`] from `kind` and `bytes`.
fn split_call_options(kind: u32, bytes: &[u8]) -> Result<(u32, &[u8], Vec<u64>), String> {
    if kind & TARGET_OPTIONS == 0 {
        return Ok((kind, bytes, Vec::new()));
    }
    let mut pos = 0usize;
    let u32_at = |pos: &mut usize, what: &str| -> Result<u32, String> {
        let b = bytes
            .get(*pos..*pos + 4)
            .ok_or_else(|| format!("call options: the bytes end before {what}"))?;
        *pos += 4;
        Ok(u32::from_le_bytes(b.try_into().expect("4 bytes")))
    };
    let bits = u32_at(&mut pos, "the option bits")?;
    let unknown = bits & !KNOWN_OPTIONS;
    if unknown != 0 {
        return Err(format!(
            "call option bit {} is not known to this library",
            unknown.trailing_zeros()
        ));
    }
    let mut tokens = Vec::new();
    if bits & OPTION_CANCEL_TOKENS != 0 {
        let n = u32_at(&mut pos, "the cancel token count")? as usize;
        let need = n
            .checked_mul(8)
            .filter(|need| pos + need <= bytes.len())
            .ok_or_else(|| {
                format!("call options: {n} cancel token handles do not fit the bytes")
            })?;
        tokens = bytes[pos..pos + need]
            .as_chunks::<8>()
            .0
            .iter()
            .map(|c| u64::from_le_bytes(*c))
            .collect();
        pos += need;
    }
    Ok((kind & !TARGET_OPTIONS, &bytes[pos..], tokens))
}

/// Default cap on calls in flight (`baml_lib_config.max_calls = 0`).
pub const DEFAULT_MAX_CALLS: usize = 16_384;

/// Event kinds. Part of the C ABI.
pub const EVENT_FINISHED: u32 = 1;
/// BAML called a host function; the host answers with `host_reply`.
pub const EVENT_HOST_CALL: u32 = 2;
/// The library let go of a host function (`host_fn`).
pub const EVENT_HOST_FN_DROPPED: u32 = 3;
/// A task a call started ended with an error nobody awaited.
pub const EVENT_UNHANDLED: u32 = 4;
/// The library let go of a host value (`host_fn` = its token).
pub const EVENT_HOST_VALUE_DROPPED: u32 = 5;
/// A host-delegated sysop (`http`, `env`, `fs`, `ws`) needs host action;
/// answer with `baml_lib_sysop_complete`.
pub const EVENT_SYSOP: u32 = 6;

/// Holds on the host values a result's bytes name: their dropped events
/// wait until the host has the bytes (README, "Host values").
pub type Holds = Vec<HostValueHold>;

pub struct Event {
    pub call: u64,
    pub kind: u32,
    pub status: Status,
    pub bytes: Vec<u8>,
    pub reply: u64,
    pub host_fn: u64,
    /// Dropped once the event is popped (outside the queue lock).
    pub holds: Holds,
}

impl Event {
    pub fn finished(call: u64, status: Status, bytes: Vec<u8>) -> Self {
        Self::finished_held(call, status, bytes, Vec::new())
    }

    pub fn finished_held(call: u64, status: Status, bytes: Vec<u8>, holds: Holds) -> Self {
        Self {
            call,
            kind: EVENT_FINISHED,
            status,
            bytes,
            reply: 0,
            host_fn: 0,
            holds,
        }
    }

    fn header(&self) -> EventHeader {
        EventHeader {
            call: self.call,
            kind: self.kind,
            status: self.status as u32,
            len: self.bytes.len() as u64,
            reply: self.reply,
            host_fn: self.host_fn,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct EventHeader {
    pub call: u64,
    pub kind: u32,
    pub status: u32,
    pub len: u64,
    pub reply: u64,
    pub host_fn: u64,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The event queue and its wake pipe. Shared (`Arc`) so drop notices from
/// the collector can be posted while the library shuts down; once closed,
/// nothing is queued and the pipe is gone.
pub struct EventSink {
    events: Mutex<Queue>,
}

struct Queue {
    events: VecDeque<Event>,
    /// `None` once the library stopped (the descriptors are closed).
    wake: Option<WakePipe>,
}

impl EventSink {
    fn new(wake: WakePipe) -> Self {
        Self {
            events: Mutex::new(Queue {
                events: VecDeque::new(),
                wake: Some(wake),
            }),
        }
    }

    #[cfg(test)]
    pub(crate) fn for_test() -> Self {
        Self::new(WakePipe::new().expect("wake pipe"))
    }

    pub fn push(&self, ev: Event) {
        let mut q = lock(&self.events);
        let Some(wake) = q.wake.as_ref() else {
            return;
        };
        let was_empty = q.events.is_empty();
        if was_empty {
            // Under the queue lock, so "pipe readable" tracks "queue non-empty".
            wake.signal();
        }
        q.events.push_back(ev);
    }

    /// Pops the next event when its bytes fit `out`. `Ok(None)`: no event.
    /// `Err(header)`: too small; the event stays queued.
    pub fn next(&self, out: &mut [u8]) -> Result<Option<EventHeader>, EventHeader> {
        let mut q = lock(&self.events);
        let Some(front) = q.events.front() else {
            if let Some(w) = q.wake.as_ref() {
                w.drain();
            }
            return Ok(None);
        };
        let header = front.header();
        if front.bytes.len() > out.len() {
            return Err(header);
        }
        let ev = q.events.pop_front().expect("front exists");
        out[..ev.bytes.len()].copy_from_slice(&ev.bytes);
        if q.events.is_empty()
            && let Some(w) = q.wake.as_ref()
        {
            w.drain();
        }
        drop(q);
        drop(ev);
        Ok(Some(header))
    }

    pub fn len(&self) -> usize {
        lock(&self.events).events.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn read_fd(&self) -> i32 {
        lock(&self.events)
            .wake
            .as_ref()
            .map_or(-1, WakePipe::read_fd)
    }

    /// Drops the queued events and closes the pipe (shutdown).
    fn close(&self) {
        let mut q = lock(&self.events);
        let wake = q.wake.take();
        let events = std::mem::take(&mut q.events);
        drop(q);
        drop(wake);
        drop(events);
    }
}

/// Drop notices of host values and host functions (`hostvalue`)
/// become events of the call that brought them in.
impl DropSink for EventSink {
    fn host_value_dropped(&self, call: u64, token: u64) {
        self.push(Event {
            call,
            kind: EVENT_HOST_VALUE_DROPPED,
            status: Status::Returned,
            bytes: Vec::new(),
            reply: 0,
            host_fn: token,
            holds: Vec::new(),
        });
    }

    fn host_fn_dropped(&self, call: u64, host_fn: u64) {
        self.push(Event {
            call,
            kind: EVENT_HOST_FN_DROPPED,
            status: Status::Returned,
            bytes: Vec::new(),
            reply: 0,
            host_fn,
            holds: Vec::new(),
        });
    }
}

/// A host call handed to a `call_sync` / `reply_sync` thread.
pub struct HostCallMsg {
    pub call: u64,
    pub reply: u64,
    pub host_fn: u64,
    pub bytes: Vec<u8>,
    issued_handles: Vec<u64>,
}

/// What a sync waiter gets back.
pub enum SyncOutcome {
    Finished {
        call: u64,
        status: Status,
        bytes: Vec<u8>,
        holds: Holds,
    },
    HostCall(HostCallMsg),
}

#[derive(Default)]
struct SyncState {
    result: Option<(Status, Vec<u8>, Holds)>,
    host_calls: VecDeque<HostCallMsg>,
    /// Shutdown ended the call: the waiter returns at once.
    shut_down: bool,
    /// A waiting thread took the result: a second thread waiting for the
    /// same call (two `reply_sync` at once) must not wait for ever.
    done: bool,
    /// Threads blocked on the condition variable: a call that finishes
    /// before its thread waits (most sync calls) skips the notification.
    waiters: usize,
    /// A cause (cancel, deadline, refused reply) ended the call: host calls
    /// still queued belong to cancelled tasks and are not handed over.
    cut: bool,
}

/// Result slot of one `call_sync`, and the host calls it must serve. Any
/// thread may wait on it: the one in `call_sync`, or one that later calls
/// `reply_sync` for this call.
pub struct SyncSlot {
    state: Mutex<SyncState>,
    cv: Condvar,
    ctl: Arc<CallCtl>,
}

impl SyncSlot {
    fn fill(&self, status: Status, bytes: Vec<u8>, holds: Holds, cut: bool) {
        let mut st = lock(&self.state);
        let unused = if st.result.is_none() && !st.done {
            st.result = Some((status, bytes, holds));
            None
        } else {
            Some(holds)
        };
        st.cut |= cut;
        let wake = st.waiters != 0;
        drop(st);
        drop(unused);
        if wake {
            self.cv.notify_all();
        }
    }

    fn push_host_call(&self, msg: HostCallMsg) {
        let mut st = lock(&self.state);
        st.host_calls.push_back(msg);
        let wake = st.waiters != 0;
        drop(st);
        if wake {
            self.cv.notify_all();
        }
    }

    fn shut_down(&self) {
        let mut st = lock(&self.state);
        st.shut_down = true;
        if st.result.is_none() {
            st.result = Some((Status::Cancelled, Vec::new(), Vec::new()));
        }
        drop(st);
        self.cv.notify_all();
    }
}

/// A call in flight: an async call until it finishes, a `call_sync` until
/// its thread has taken the result.
struct CallEntry {
    ctl: Arc<CallCtl>,
    sync: Option<Arc<SyncSlot>>,
}

/// Where a finished call's result goes.
enum Delivery {
    /// The event queue (an async `call`).
    Queue,
    /// A host thread blocked in `call_sync`.
    Waiter(Arc<SyncSlot>),
}

struct ReplyEntry {
    slot: Arc<ReplySlot>,
    call: u64,
    /// Handed to a sync thread: answered with `reply_sync`.
    sync: bool,
}

#[derive(Clone, Copy, Debug)]
pub enum ReplyError {
    /// No host call waits for this reply id.
    Unknown,
    /// The host call belongs to the other reply function.
    Wrong,
}

/// Settings from `baml_lib_config`.
#[derive(Default, Clone, Debug)]
pub struct Config {
    /// Worker threads; 0 = the runtime's default.
    pub workers: u32,
    /// Cap on calls in flight; 0 = [`DEFAULT_MAX_CALLS`].
    pub max_calls: u32,
    /// Optional explicit per-capability sysop policy table.
    pub sysop_policy: Option<SysopPolicyTable>,
    /// Optional static environment override map (fast Rust-side lookup).
    pub env_overrides: Option<HashMap<String, Vec<u8>>>,
}

pub struct Library {
    pub engine: Arc<Engine>,
    pub program: Arc<Program>,
    pub handles: Arc<HandleTable>,
    pub realized_types: Arc<RealizedTypeInterner>,
    pub call_host_values: Arc<CallHostValues>,
    describe: Vec<u8>,
    digest: [u8; 32],
    pub events: Arc<EventSink>,
    pub sysop_bridge: Arc<BoundarySysopHost>,
    running: Mutex<HashMap<u64, CallEntry>>,
    deadlines: Arc<DeadlineTimer>,
    kept: Mutex<HashMap<u64, (Vec<u8>, Holds)>>,
    /// Type objects of derived functions, rooted for every collection.
    type_roots: Box<TypeRoots>,
    type_roots_reg: Mutex<Option<RootsRegistration>>,
    /// Derived functions by (generic function, type arguments as JSON):
    /// their id and `describe` entry.
    instances: Mutex<HashMap<InstanceKey, (FuncId, Vec<u8>)>>,
    replies: Mutex<HashMap<u64, ReplyEntry>>,
    pub generation: u64,
    max_calls: usize,
    in_flight: AtomicUsize,
    /// Threads admitting a call, running one inline, or using the
    /// scheduler (cancel, replies). `stop` waits for zero.
    active: AtomicUsize,
    stopped: AtomicBool,
    stat_sync_inline: AtomicU64,
    stat_sync_submitted: AtomicU64,
    stat_refused_full: AtomicU64,
}

/// Libraries of this copy of the code not yet freed (debug builds report it
/// in `stats` as `libraries_alive`, for the shutdown tests).
static ALIVE: AtomicUsize = AtomicUsize::new(0);

impl Drop for Library {
    fn drop(&mut self) {
        ALIVE.fetch_sub(1, Ordering::SeqCst);
    }
}

/// A derived function's key: the generic function and its type arguments
/// as `describe` JSON.
type InstanceKey = (FuncId, String);

/// The type objects of derived functions (their type arguments), one list
/// per derived function, made on first call and kept for the library's
/// life. A root of every collection (`visit_type_roots`): a collection moves
/// them and updates the lists, so a call reads them after its last
/// allocation.
#[derive(Default)]
struct TypeRoots(Mutex<HashMap<FuncId, Vec<Value>>>);

impl TypeRoots {
    fn get(&self, id: FuncId) -> Option<Vec<Value>> {
        lock(&self.0).get(&id).cloned()
    }

    /// Keeps the first list made for `id` (two calls may race to make one).
    fn insert(&self, id: FuncId, vals: Vec<Value>) {
        lock(&self.0).entry(id).or_insert(vals);
    }
}

// SAFETY: type objects are heap values only touched on workers; the map is
// behind a mutex.
unsafe impl Send for TypeRoots {}
unsafe impl Sync for TypeRoots {}

/// The collector's visitor of [`TypeRoots`] (all mutators are stopped).
///
/// # Safety
/// `context` is the library's boxed `TypeRoots`, registered in `start` and
/// removed in `stop`.
unsafe fn visit_type_roots(context: *const std::ffi::c_void, visit: &mut dyn FnMut(*mut Value)) {
    // SAFETY: caller contract.
    let roots = unsafe { &*context.cast::<TypeRoots>() };
    for vals in lock(&roots.0).values_mut() {
        for v in vals {
            visit(std::ptr::from_mut(v));
        }
    }
}

/// Derived function ids handed out by earlier libraries of this copy of the
/// code (each one's count is added at its `stop`): a derived id is never
/// reused in the process.
static DERIVED_IDS: AtomicU32 = AtomicU32::new(0);

/// Successful starts of a library in this process (`stats` "generation").
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Process-wide call and reply ids: they never repeat across shutdown and
/// init, so a stale id never names a new call.
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn new_id() -> u64 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

/// Payload kept alongside a watched failed future until GC determines
/// whether anyone awaited it.
struct UnhandledNote {
    sink: Weak<EventSink>,
    call: u64,
    status: Status,
    bytes: Vec<u8>,
    holds: Holds,
}

/// Scheduler hook for failed spawned tasks: snapshots the error bytes now
/// (while the future and error are live) and watches the future until GC.
unsafe fn on_task_failed(
    ctx: *const std::ffi::c_void,
    worker: &mut bex2_embed::heap::OSWorker,
    call: u64,
    future: Value,
    error: Value,
    context: Value,
) {
    // SAFETY: `Library::start` passes the live `Arc<Library>` pointer and
    // `Library::stop` clears the hook before teardown.
    let lib = unsafe { &*ctx.cast::<Library>() };
    let mut enc = Encoder {
        worker,
        program: &lib.program,
        handles: &lib.handles,
        realized_types: &lib.realized_types,
    };
    let mut bytes = Vec::new();
    let (status, holds) = match classify_thrown(error) {
        ThrownKind::Exited(code) => {
            bytes = code.to_le_bytes().to_vec();
            (Status::Exited, Vec::new())
        }
        ThrownKind::Panicked => match enc.thrown_unhandled_held(error, &mut bytes) {
            Ok(holds) => {
                crate::encode::encode_stack_trace(context, &mut bytes);
                (Status::Panicked, holds)
            }
            Err(e) => {
                bytes = e.into_bytes();
                (Status::Refused, Vec::new())
            }
        },
        ThrownKind::Threw => match enc.thrown_unhandled_held(error, &mut bytes) {
            Ok(holds) => {
                crate::encode::encode_stack_trace(context, &mut bytes);
                (Status::Threw, holds)
            }
            Err(e) => {
                bytes = e.into_bytes();
                (Status::Refused, Vec::new())
            }
        },
    };
    let note = Box::into_raw(Box::new(UnhandledNote {
        sink: Arc::downgrade(&lib.events),
        call,
        status,
        bytes,
        holds,
    }));
    let w = bex2_embed::heap::Worker::new(worker);
    // SAFETY: `report_unhandled` and `forget_unhandled` take ownership of the
    // `Box<UnhandledNote>` once and never touch the BAML heap.
    if !unsafe {
        w.watch_future(
            future,
            report_unhandled,
            forget_unhandled,
            note.cast::<std::ffi::c_void>(),
        )
    } {
        // SAFETY: `note` was not registered with the heap.
        drop(unsafe { Box::from_raw(note) });
    }
}

/// The failed task's future died unobserved: report `EVENT_UNHANDLED` to the host.
unsafe extern "C" fn report_unhandled(data: *mut std::ffi::c_void) {
    // SAFETY: `Box<UnhandledNote>` created in `on_task_failed`, invoked once.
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
            holds: note.holds,
        });
    }
}

/// The failed task's future died observed (or the heap tore down): drop quietly.
unsafe extern "C" fn forget_unhandled(data: *mut std::ffi::c_void) {
    // SAFETY: `Box<UnhandledNote>` created in `on_task_failed`, invoked once.
    drop(unsafe { Box::from_raw(data.cast::<UnhandledNote>()) });
}

/// Routes host calls back into the library (weak: closures can outlive it).
struct Router {
    lib: Weak<Library>,
    handles: Arc<HandleTable>,
}

impl HostSink for Router {
    fn post_host_call(
        &self,
        call: u64,
        host_fn: u64,
        args: Vec<u8>,
        issued_handles: Vec<u64>,
        slot: Arc<ReplySlot>,
    ) -> u64 {
        let Some(lib) = self.lib.upgrade() else {
            for h in issued_handles {
                self.handles.release(h);
            }
            return 0;
        };
        lib.post_host_call(call, host_fn, args, issued_handles, slot)
    }

    fn refuse_call(&self, call: u64, why: &Violation) -> bool {
        let Some(lib) = self.lib.upgrade() else {
            return false;
        };
        lib.refuse_call(
            call,
            Refusal {
                message: why.message.clone(),
                violation: why.violation,
                class_name: why.class_name.clone(),
                language: why.language.clone(),
            },
        )
    }
}

/// Counts a thread in [`Library::active`] while it lives.
pub(crate) struct Active<'a>(&'a Library);

impl Drop for Active<'_> {
    fn drop(&mut self) {
        self.0.active.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Library {
    /// Starts the runtime and builds the program model.
    pub fn start(
        tables: ProgramTables,
        export_table: &'static bex2_abi::ExportTable,
        manifest_bytes: &[u8],
        config: Config,
    ) -> Result<Arc<Self>, String> {
        // Everything that can fail comes first.
        let manifest = Manifest::parse(manifest_bytes)?;
        let wake = WakePipe::new()?;
        let events = Arc::new(EventSink::new(wake));
        let sysop_bridge = BoundarySysopHost::new(&events);
        let policy = config.sysop_policy.unwrap_or_default();
        let host_sysops = HostSysops::try_from_wire(
            policy,
            Some(Arc::clone(&sysop_bridge) as Arc<dyn bex2_embed::sysops::SysopHost>),
            config.env_overrides.map(Arc::new),
        )?;
        let engine = match Engine::start(tables, config.workers as usize, host_sysops) {
            Ok(engine) => engine,
            Err(e) => {
                HostSysops::default().apply();
                return Err(e);
            }
        };
        // SAFETY: program init ran, so the export table's types are patched.
        let program = match unsafe { Program::new(export_table, &manifest) } {
            Ok(mut p) => {
                // Derived ids are never reused in this process: this library's
                // start after every one handed out before a restart.
                p.set_derived_base(DERIVED_IDS.load(Ordering::SeqCst));
                Arc::new(p)
            }
            Err(e) => {
                sysop_bridge.shutdown();
                engine.shutdown();
                HostSysops::default().apply();
                return Err(e);
            }
        };
        let mut describe_json = describe::describe(&program);
        let digest = describe::interface_digest(&describe_json);
        // What this library supports beyond format 5 itself (not part of the
        // interface digest; a format-5 SDK runtime ignores the key).
        describe_json["capabilities"] = serde_json::json!(CAPABILITIES);
        // Inits are serialized: this is the number this one gets if it succeeds.
        let generation = GENERATION.load(Ordering::SeqCst) + 1;
        let Ok(gen_tag) = u16::try_from(generation) else {
            sysop_bridge.shutdown();
            engine.shutdown();
            HostSysops::default().apply();
            return Err("library initialization generation limit exceeded (max 65535)".to_string());
        };
        let handles = Arc::new(HandleTable::new(gen_tag));
        let realized_types = Arc::new(RealizedTypeInterner::from_program(&program));
        let call_host_values = Arc::new(CallHostValues::default());
        let deadlines = DeadlineTimer::new(&engine);
        let max_calls = if config.max_calls == 0 {
            DEFAULT_MAX_CALLS
        } else {
            config.max_calls as usize
        };
        GENERATION.store(generation, Ordering::SeqCst);
        ALIVE.fetch_add(1, Ordering::SeqCst);
        let lib = Arc::new(Self {
            engine,
            program: Arc::clone(&program),
            handles: Arc::clone(&handles),
            realized_types: Arc::clone(&realized_types),
            call_host_values: Arc::clone(&call_host_values),
            describe: describe_json.to_string().into_bytes(),
            digest,
            events,
            sysop_bridge,
            running: Mutex::new(HashMap::new()),
            deadlines,
            kept: Mutex::new(HashMap::new()),
            instances: Mutex::new(HashMap::new()),
            type_roots: Box::default(),
            type_roots_reg: Mutex::new(None),
            replies: Mutex::new(HashMap::new()),
            generation,
            max_calls,
            in_flight: AtomicUsize::new(0),
            active: AtomicUsize::new(0),
            stopped: AtomicBool::new(false),
            stat_sync_inline: AtomicU64::new(0),
            stat_sync_submitted: AtomicU64::new(0),
            stat_refused_full: AtomicU64::new(0),
        });
        HostRegistry::install(
            program,
            Arc::clone(&handles),
            realized_types,
            call_host_values,
            Arc::new(Router {
                lib: Arc::downgrade(&lib),
                handles,
            }),
        );
        // SAFETY: the roots are boxed (a stable address) and removed in
        // `stop`, before the library and its box go.
        let reg = unsafe {
            lib.engine.register_roots(
                visit_type_roots,
                std::ptr::from_ref::<TypeRoots>(&lib.type_roots).cast(),
            )
        };
        *lock(&lib.type_roots_reg) = Some(reg);
        // SAFETY: `lib` lives until `stop`, which clears this hook before
        // shutting down the engine.
        unsafe {
            lib.engine.set_task_failed_hook(Some((
                on_task_failed,
                Arc::as_ptr(&lib).cast::<std::ffi::c_void>(),
            )));
        }
        install_drop_sink(Some(Arc::clone(&lib.events) as Arc<dyn DropSink>));
        Ok(lib)
    }

    /// Counts the caller in `active` unless the library is stopping.
    pub(crate) fn enter(&self) -> Option<Active<'_>> {
        // SeqCst on both sides: either this sees `stopped`, or `stop` sees the count.
        self.active.fetch_add(1, Ordering::SeqCst);
        if self.stopped.load(Ordering::SeqCst) {
            self.active.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        Some(Active(self))
    }

    /// Allocates a fresh process-unique staging id for `baml_lib_take`.
    #[allow(clippy::unused_self)]
    pub(crate) fn new_take_id(&self) -> u64 {
        new_id()
    }

    /// Stops the library (see the module doc). Called once, by
    /// `baml_lib_shutdown`; any other function may run meanwhile.
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        while self.active.load(Ordering::SeqCst) != 0 {
            thread::sleep(Duration::from_micros(200));
        }
        self.deadlines.shutdown();
        self.sysop_bridge.shutdown();
        HostRegistry::uninstall();
        install_drop_sink(None);
        // `instantiate` is counted in `active`: no derived function is added
        // after this.
        DERIVED_IDS.fetch_add(self.program.derived_count() as u32, Ordering::SeqCst);
        // SAFETY: cleared while `self` is still alive and before worker shutdown.
        unsafe { self.engine.set_task_failed_hook(None) };
        self.engine.shutdown();
        // Keep `type_roots_reg` registered until workers have stopped so any
        // in-flight generic call allocating during decode keeps its cached
        // `type_roots` visited by GC.
        let _ = lock(&self.type_roots_reg).take();
        self.call_host_values.clear();
        HostSysops::default().apply();
        // Every call still in the table is waiting (or was never started):
        // a blocked sync thread returns Cancelled; async calls end without
        // an event.
        let calls: Vec<CallEntry> = lock(&self.running).drain().map(|(_, e)| e).collect();
        for e in calls {
            if let Some(s) = e.sync {
                s.shut_down();
            }
        }
        lock(&self.replies).clear();
        self.events.close();
    }

    pub fn describe(&self) -> &[u8] {
        &self.describe
    }

    pub fn digest(&self) -> &[u8; 32] {
        &self.digest
    }

    pub fn wake_fd(&self) -> i32 {
        self.events.read_fd()
    }

    /// Counters for monitoring and tests, as JSON (every field of the old
    /// `baml_lib_stats`).
    pub fn stats(&self) -> Vec<u8> {
        let mut doc = serde_json::json!({
            "calls_in_flight": self.in_flight.load(Ordering::Relaxed),
            "max_calls": self.max_calls,
            "sync_inline": self.stat_sync_inline.load(Ordering::Relaxed),
            "sync_submitted": self.stat_sync_submitted.load(Ordering::Relaxed),
            "refused_full": self.stat_refused_full.load(Ordering::Relaxed),
            "generation": self.generation,
            "guests": self.engine.guests(),
            "events_queued": self.events.len(),
            "host_calls_waiting": lock(&self.replies).len(),
            "results_kept": lock(&self.kept).len(),
            "handles": self.handles.strong_count(),
            "weak_handles": self.handles.weak_count(),
            "handle_counts": self.handles.counts(),
            "call_host_values": self.call_host_values.count(),
            "deadlines": self.deadlines.armed(),
            "derived_functions": self.program.derived_count(),
        });
        if cfg!(debug_assertions) {
            doc["libraries_alive"] = ALIVE.load(Ordering::SeqCst).into();
        }
        doc.to_string().into_bytes()
    }

    /// Checks the target; returns what the call runs.
    fn resolve(&self, target_kind: u32, target: u64) -> Result<Target, String> {
        match target_kind {
            TARGET_EXPORT => {
                let id =
                    u32::try_from(target).map_err(|_| format!("no function with id {target}"))?;
                let f = self.program.function(id).ok_or_else(|| {
                    if self.program.is_stale_derived(id) {
                        format!(
                            "no function with id {target}: it was instantiated before a restart \
                             (baml_lib_shutdown, baml_lib_init); instantiate again"
                        )
                    } else {
                        format!("no function with id {target}")
                    }
                })?;
                if f.type_params > 0 {
                    return Err(format!(
                        "generic function `{}` takes {} type argument(s) and must be instantiated \
                         with baml_lib_instantiate before calling",
                        f.qualified_name, f.type_params
                    ));
                }
                if !Engine::can_wait() && f.may_wait {
                    return Err(format!(
                        "function `{}` can wait (sleep, await, spawn, I/O, or a call through a \
                         function value), and this platform cannot switch tasks yet",
                        f.qualified_name
                    ));
                }
                Ok(Target::Export(id))
            }
            TARGET_CALLABLE => {
                // Named by the host now: a released handle is refused, even
                // while bytes accepted earlier still keep its GC root alive.
                if !self.handles.contains(target) {
                    return Err(format!("unknown or released handle {target:#x}"));
                }
                // Whether a function value waits is not known before it
                // runs; where calls cannot switch tasks it may not run.
                if !Engine::can_wait() {
                    return Err(
                        "a function value may wait (nothing says it does not), and this \
                         platform cannot switch tasks yet"
                            .to_string(),
                    );
                }
                Ok(Target::Callable(target))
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

    /// Resolves, admits, and arms the deadline of a new call.
    fn accept(
        &self,
        target_kind: u32,
        target: u64,
        timeout_ms: u64,
        cancel_tokens: &[u64],
    ) -> Result<(Target, Arc<CallCtl>), String> {
        let func = self.resolve(target_kind, target)?;
        // Named by the host now: a released token handle is refused, even
        // while bytes accepted earlier still pin its slot. That it is a
        // `baml.spawn.CancelToken` is checked on the worker (it reads the
        // object).
        if let Some(h) = cancel_tokens.iter().find(|h| !self.handles.contains(**h)) {
            return Err(format!(
                "call options: cancel token handle {h:#x} is unknown or released"
            ));
        }
        self.admit()?;
        let ctl = Arc::new(CallCtl::default());
        if timeout_ms != 0
            && let Err(why) = self.deadlines.arm(&ctl, Duration::from_millis(timeout_ms))
        {
            self.in_flight.fetch_sub(1, Ordering::AcqRel);
            return Err(why);
        }
        Ok((func, ctl))
    }

    /// `baml_lib_call`. Returns the call id; the result arrives as an event.
    pub fn call(
        self: &Arc<Self>,
        target_kind: u32,
        target: u64,
        args: &[u8],
        timeout_ms: u64,
    ) -> u64 {
        let call = new_id();
        let (target_kind, args, cancel_tokens) = match split_call_options(target_kind, args) {
            Ok(t) => t,
            Err(why) => {
                // Malformed bytes: nothing in them is reported.
                self.events
                    .push(Event::finished(call, Status::Refused, why.into_bytes()));
                return call;
            }
        };
        let Some(_active) = self.enter() else {
            self.report_unread_args(call, target_kind, args);
            self.events.push(Event::finished(
                call,
                Status::Refused,
                b"the library is shutting down".to_vec(),
            ));
            return call;
        };
        let (target, ctl) = match self.accept(target_kind, target, timeout_ms, &cancel_tokens) {
            Ok(t) => t,
            Err(why) => {
                self.report_unread_args(call, target_kind, args);
                self.events
                    .push(Event::finished(call, Status::Refused, why.into_bytes()));
                return call;
            }
        };
        lock(&self.running).insert(
            call,
            CallEntry {
                ctl: Arc::clone(&ctl),
                sync: None,
            },
        );
        // Decoded later, on a worker: capture the `GcHandle`s of all handles in
        // the arguments (and target / cancel tokens) so the host may release
        // them as soon as this returns.
        let captured = self.capture_call(&target, args, &cancel_tokens);
        self.engine.submit(Box::new(CallReq {
            lib: Arc::downgrade(self),
            call,
            target,
            entry: None,
            cancel_tokens,
            args: args.to_vec(),
            ctl,
            delivery: Some(Delivery::Queue),
            captured: Some(captured),
            args_read: false,
        }));
        call
    }

    /// `baml_lib_future_await`: awaits a `Future` handle asynchronously on the
    /// M:N scheduler (zero spawned OS threads, full `baml_lib_cancel` &
    /// `timeout_ms` support). Result arrives as `BAML_LIB_EVENT_FINISHED`.
    pub fn future_await(
        self: &Arc<Self>,
        handle: u64,
        flags: u32,
        timeout_ms: u64,
    ) -> Result<u64, (i32, String)> {
        let Some(_active) = self.enter() else {
            return Err((-1, "the library is shutting down".to_string()));
        };
        if flags != 0 {
            return Err((-2, format!("unknown future_await flags {flags:#x}")));
        }
        if !Engine::can_wait() {
            return Err((
                -9,
                "awaiting a future requires task switching, which this platform lacks".to_string(),
            ));
        }
        let Some(gc_handle) = self.handles.resolve(handle) else {
            return Err((5, format!("unknown or released handle {handle:#x}")));
        };
        let is_future = self
            .engine
            .on_guest_blocking(|w| {
                let w = unsafe { &*w };
                let val = w.resolve_root(&gc_handle);
                Worker::layout(val) == Some(bex2_embed::heap::ObjectLayout::Future)
            })
            .ok_or_else(|| {
                (
                    -4,
                    "guest worker panicked validating future handle".to_string(),
                )
            })?;
        if !is_future {
            drop(gc_handle);
            return Err((-5, format!("handle {handle:#x} does not name a future")));
        }
        let call = new_id();
        self.admit().map_err(|e| (-9, e))?;
        let ctl = Arc::new(CallCtl::default());
        if timeout_ms != 0
            && let Err(why) = self.deadlines.arm(&ctl, Duration::from_millis(timeout_ms))
        {
            self.in_flight.fetch_sub(1, Ordering::AcqRel);
            drop(gc_handle);
            return Err((-9, why));
        }
        lock(&self.running).insert(
            call,
            CallEntry {
                ctl: Arc::clone(&ctl),
                sync: None,
            },
        );
        let captured = CapturedHandles::from_single(handle, gc_handle);
        self.engine.submit(Box::new(CallReq {
            lib: Arc::downgrade(self),
            call,
            target: Target::Future(handle),
            entry: None,
            cancel_tokens: Vec::new(),
            args: Vec::new(),
            ctl,
            delivery: Some(Delivery::Queue),
            captured: Some(captured),
            args_read: true,
        }));
        Ok(call)
    }

    /// `baml_lib_call_sync`: runs the call on this thread when its function
    /// cannot wait (else on the workers), then waits for its result or its
    /// first host call.
    pub fn call_sync(
        self: &Arc<Self>,
        target_kind: u32,
        target: u64,
        args: &[u8],
        timeout_ms: u64,
    ) -> SyncOutcome {
        let call = new_id();
        let refused = |why: String| SyncOutcome::Finished {
            call,
            status: Status::Refused,
            bytes: why.into_bytes(),
            holds: Vec::new(),
        };
        let (target_kind, args, cancel_tokens) = match split_call_options(target_kind, args) {
            Ok(t) => t,
            Err(why) => return refused(why),
        };
        // Counted until the call is handed over or its inline run returns:
        // `stop` waits for that, so it never stops a call that computes.
        let Some(active) = self.enter() else {
            self.report_unread_args(call, target_kind, args);
            return refused("the library is shutting down".to_string());
        };
        let (target, ctl) = match self.accept(target_kind, target, timeout_ms, &cancel_tokens) {
            Ok(t) => t,
            Err(why) => {
                self.report_unread_args(call, target_kind, args);
                return refused(why);
            }
        };
        let slot = Arc::new(SyncSlot {
            state: Mutex::new(SyncState::default()),
            cv: Condvar::new(),
            ctl: Arc::clone(&ctl),
        });
        lock(&self.running).insert(
            call,
            CallEntry {
                ctl: Arc::clone(&ctl),
                sync: Some(Arc::clone(&slot)),
            },
        );
        let may_wait = match &target {
            Target::Export(func) => self.program.function(*func).is_none_or(|f| f.may_wait),
            Target::Callable(_) => true,
            Target::Future(_) => unreachable!("future_await is async only"),
        };
        let captured = Some(self.capture_call(&target, args, &cancel_tokens));
        let req: Box<dyn CallBody> = Box::new(CallReq {
            lib: Arc::downgrade(self),
            call,
            target,
            entry: None,
            cancel_tokens,
            args: args.to_vec(),
            ctl,
            delivery: Some(Delivery::Waiter(Arc::clone(&slot))),
            captured,
            args_read: false,
        });
        if may_wait && Engine::can_wait() {
            self.stat_sync_submitted.fetch_add(1, Ordering::Relaxed);
            self.engine.submit(req);
        } else {
            match self.engine.run_inline(req) {
                Ok(()) => {
                    self.stat_sync_inline.fetch_add(1, Ordering::Relaxed);
                }
                Err(req) => {
                    // Every guest is busy: the workers run it.
                    self.stat_sync_submitted.fetch_add(1, Ordering::Relaxed);
                    self.engine.submit(req);
                }
            }
        }
        drop(active);
        self.wait_sync(call, &slot)
    }

    /// Waits on the calling thread until the sync call finishes or needs a
    /// host function, whichever comes first (host calls first: they hold a
    /// task).
    fn wait_sync(&self, call: u64, slot: &Arc<SyncSlot>) -> SyncOutcome {
        let mut st = lock(&slot.state);
        loop {
            if st.shut_down {
                let (status, bytes, holds) =
                    st.result
                        .take()
                        .unwrap_or((Status::Cancelled, Vec::new(), Vec::new()));
                return SyncOutcome::Finished {
                    call,
                    status,
                    bytes,
                    holds,
                };
            }
            if let Some(msg) = self.next_host_call(slot, &mut st) {
                return SyncOutcome::HostCall(msg);
            }
            if let Some((status, bytes, holds)) = st.result.take() {
                drop(st);
                // Stop routing host calls here, then serve any that slipped in
                // (they are pushed under the `running` lock).
                let entry = lock(&self.running).remove(&call);
                let mut st = lock(&slot.state);
                if let Some(msg) = self.next_host_call(slot, &mut st) {
                    st.result = Some((status, bytes, holds));
                    drop(st);
                    if let Some(entry) = entry {
                        lock(&self.running).insert(call, entry);
                    }
                    return SyncOutcome::HostCall(msg);
                }
                st.done = true;
                let wake = st.waiters != 0;
                drop(st);
                if wake {
                    slot.cv.notify_all();
                }
                return SyncOutcome::Finished {
                    call,
                    status,
                    bytes,
                    holds,
                };
            }
            if st.done {
                return SyncOutcome::Finished {
                    call,
                    status: Status::Refused,
                    bytes: b"another thread waiting for this call took its result".to_vec(),
                    holds: Vec::new(),
                };
            }
            st.waiters += 1;
            st = slot
                .cv
                .wait(st)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            st.waiters -= 1;
        }
    }

    /// The next queued host call that may be handed over. Once a cause ended
    /// the call (or fired: the call's tasks may not have noticed it yet),
    /// queued host calls belong to cancelled tasks: they are forgotten, and
    /// the call's end is returned instead.
    fn next_host_call(&self, slot: &SyncSlot, st: &mut SyncState) -> Option<HostCallMsg> {
        while let Some(msg) = st.host_calls.pop_front() {
            let cut = st.cut || slot.ctl.effective_cause() != CAUSE_NONE;
            if !cut && lock(&self.replies).contains_key(&msg.reply) {
                return Some(msg);
            }
            // Lock order: a slot, then `replies` (nothing takes them the other way).
            lock(&self.replies).remove(&msg.reply);
            for h in msg.issued_handles {
                self.handles.release(h);
            }
        }
        None
    }

    /// `baml_lib_reply_sync`: answers, then waits for that call on this thread.
    pub fn reply_sync(
        &self,
        reply: u64,
        status: u32,
        bytes: &[u8],
    ) -> Result<SyncOutcome, ReplyError> {
        let (call, sync) = {
            let Some(_active) = self.enter() else {
                return Err(ReplyError::Unknown);
            };
            let entry = self.take_reply(reply, true)?;
            // The call this thread then waits for must still be known before
            // the answer is delivered: otherwise nothing is delivered (the
            // reply stays answerable) and the host is told UNKNOWN_REPLY.
            // Capture the `SyncSlot` while `_active` holds so shutdown or
            // concurrent completion after `_active` drops cannot turn a
            // delivered reply into UNKNOWN_REPLY.
            let sync = lock(&self.running)
                .get(&entry.call)
                .and_then(|e| e.sync.clone());
            let Some(sync) = sync else {
                lock(&self.replies).insert(reply, entry);
                return Err(ReplyError::Unknown);
            };
            // Arguments kept for `take` are not needed once answered.
            let forgotten = lock(&self.kept).remove(&reply);
            drop(forgotten);
            // After a cause ended the call nobody reads the answer; the
            // call's end is still collected below.
            let _ = entry.slot.answer(status, bytes.to_vec());
            (entry.call, sync)
        };
        // Not counted while waiting (as in `call_sync`): `stop` ends the wait.
        Ok(self.wait_sync(call, &sync))
    }

    /// `baml_lib_host_reply`.
    pub fn host_reply(&self, reply: u64, status: u32, bytes: &[u8]) -> Result<(), ReplyError> {
        // Counted: the wake uses the scheduler, which `stop` frees.
        let Some(_active) = self.enter() else {
            return Err(ReplyError::Unknown);
        };
        let entry = self.take_reply(reply, false)?;
        debug_delay(DebugPoint::Race);
        let _ = entry.slot.answer(status, bytes.to_vec());
        Ok(())
    }

    /// Removes reply `reply` if it belongs to the reply function asking
    /// (`sync`: `reply_sync`).
    fn take_reply(&self, reply: u64, sync: bool) -> Result<ReplyEntry, ReplyError> {
        let mut r = lock(&self.replies);
        match r.get(&reply) {
            None => Err(ReplyError::Unknown),
            Some(e) if e.sync != sync => Err(ReplyError::Wrong),
            Some(_) => Ok(r.remove(&reply).expect("present")),
        }
    }

    /// Registers a waiting host call of `call`'s code and posts it: to that
    /// call's thread when it is a `call_sync` whose result the thread has not
    /// taken yet, else as an event carrying `call` (which may name a call
    /// that already returned: tasks outlive the call that started them).
    fn post_host_call(
        &self,
        call: u64,
        host_fn: u64,
        args: Vec<u8>,
        issued_handles: Vec<u64>,
        slot: Arc<ReplySlot>,
    ) -> u64 {
        let running = lock(&self.running);
        if running
            .get(&call)
            .is_some_and(|e| e.ctl.cause() != CAUSE_NONE)
        {
            drop(running);
            for h in issued_handles {
                self.handles.release(h);
            }
            return 0;
        }
        let reply = new_id();
        let sync = running.get(&call).and_then(|e| e.sync.clone());
        lock(&self.replies).insert(
            reply,
            ReplyEntry {
                slot,
                call,
                sync: sync.is_some(),
            },
        );
        let msg = HostCallMsg {
            call,
            reply,
            host_fn,
            bytes: args,
            issued_handles,
        };
        if let Some(sync) = sync {
            // Under the `running` lock: `wait_sync` removes the entry under it
            // before its last look at the slot.
            sync.push_host_call(msg);
            return reply;
        }
        drop(running);
        self.events.push(Event {
            call,
            kind: EVENT_HOST_CALL,
            status: Status::Returned,
            bytes: msg.bytes,
            reply,
            host_fn,
            holds: Vec::new(),
        });
        reply
    }

    /// Forgets the event host calls of `call` (a cause ended it: its tasks
    /// were cancelled and stopped waiting), so a late `host_reply` gets
    /// `UNKNOWN_REPLY`.
    fn forget_event_replies(&self, call: u64) {
        lock(&self.replies).retain(|_, e| e.sync || e.call != call);
    }

    /// `baml_lib_cancel`: fires the call's token. False when the call is
    /// unknown, a `call_sync`, or already finished.
    pub fn cancel(&self, call: u64) -> bool {
        // Counted: the token wakes tasks through the scheduler, which `stop` frees.
        let Some(_active) = self.enter() else {
            return false;
        };
        let ctl = match lock(&self.running).get(&call) {
            Some(CallEntry { ctl, sync: None }) => Arc::clone(ctl),
            _ => return false,
        };
        debug_delay(DebugPoint::Race);
        ctl.cancel(&self.engine, CAUSE_CANCELLED)
    }

    /// `baml_lib_instantiate`: the function derived from generic function
    /// `func` with the type arguments in `type_args_json` (a JSON array of
    /// types in `describe`'s form). Returns its id and its `describe` entry
    /// (JSON). The same function and type arguments give the same id, from
    /// any thread. `Err`: a message naming what was wrong.
    pub fn instantiate(&self, func: u64, type_args_json: &[u8]) -> Result<(u64, Vec<u8>), String> {
        // Counted: `stop` adds this library's derived ids to the process
        // count once nothing can add another.
        let _active = self.enter().ok_or("the library is shutting down")?;
        let program = &self.program;
        let id = u32::try_from(func).map_err(|_| format!("no function with id {func}"))?;
        let f = program
            .function(id)
            .ok_or_else(|| format!("no function with id {func}"))?;
        if f.instance_of.is_some() {
            return Err(format!(
                "function {func} is already an instantiation; instantiate the generic function"
            ));
        }
        if f.type_params == 0 {
            return Err(format!("function `{}` is not generic", f.qualified_name));
        }
        let json: serde_json::Value = serde_json::from_slice(type_args_json)
            .map_err(|e| format!("the type arguments are not JSON: {e}"))?;
        let items = json
            .as_array()
            .ok_or("the type arguments must be a JSON array of types in describe's form")?;
        let names = &f.type_param_names;
        if items.len() != f.type_params as usize {
            return Err(format!(
                "function `{}` takes {} type argument(s) ({}), got {}",
                f.qualified_name,
                f.type_params,
                names.join(", "),
                items.len()
            ));
        }
        let mut tys = Vec::with_capacity(items.len());
        for (i, j) in items.iter().enumerate() {
            let name = names.get(i).map_or("?", String::as_str);
            let ty = program
                .ty_from_describe(j)
                .map_err(|e| format!("type argument {i} (`{name}`): {e}"))?;
            if program.realized(&ty).is_none() {
                return Err(format!(
                    "type argument {i} (`{name}`): `{}` cannot be realized at run time (a \
                     type parameter, an erased type, or a type the program has no run-time \
                     object for)",
                    describe::ty_json(program, &ty)
                ));
            }
            tys.push(ty);
        }
        for (i, ty) in tys.iter().enumerate() {
            let name = names.get(i).map_or("?", String::as_str);
            for bound in f.bounds.get(i).into_iter().flatten() {
                self.check_bound(i, name, ty, bound, &tys)?;
            }
        }
        let type_args =
            serde_json::Value::Array(tys.iter().map(|t| describe::ty_json(program, t)).collect());
        // Keyed by the types themselves, not their describe form: a
        // recursive alias named by the host (checked at every depth) and
        // its describe form (unrolled once, `unknown` below) read alike
        // but are different instantiations.
        let key = (id, format!("{tys:?}"));
        let mut inst = lock(&self.instances);
        if let Some((derived, json)) = inst.get(&key) {
            return Ok((u64::from(*derived), json.clone()));
        }
        let sub = |t: &Ty| Program::substitute(t, &tys);
        let derived_fn = crate::program::Function {
            name: f.name.clone(),
            qualified_name: f.qualified_name.clone(),
            doc: f.doc.clone(),
            params: f
                .params
                .iter()
                .map(|p| crate::program::Param {
                    name: p.name.clone(),
                    ty: sub(&p.ty),
                    has_default: p.has_default,
                    default_digest: p.default_digest,
                })
                .collect(),
            returns: sub(&f.returns),
            throws: sub(&f.throws),
            may_wait: f.may_wait,
            method_of: f.method_of,
            type_params: 0,
            type_param_names: Vec::new(),
            trampoline: f.trampoline,
            // A default method passes its frame, the host's arguments
            // substituted; any other function the arguments themselves.
            instance_of: Some((
                id,
                f.frame
                    .as_ref()
                    .map_or_else(|| tys.clone(), |fr| fr.iter().map(sub).collect()),
            )),
            bounds: Vec::new(),
            implements: f.implements.as_ref().map(|i| crate::program::ImplOf {
                interface: i.interface.clone(),
                args: i.args.iter().map(sub).collect(),
                method: i.method.clone(),
                default: i.default,
            }),
            frame: None,
            virtual_method: f.virtual_method.clone(),
        };
        // A projection still unresolved with a known base (`Bag.Item` of
        // `Fixed<string>`, when only `Fixed<int>` implements `Bag`) cannot
        // be typed: refused, named.
        let sig = derived_fn
            .params
            .iter()
            .map(|p| &p.ty)
            .chain([&derived_fn.returns, &derived_fn.throws]);
        for t in sig {
            if let Some((member, base)) = crate::program::unresolved_projection(t) {
                return Err(format!(
                    "`{member}` of `{}` cannot be resolved in `{}`: no `implements` block \
                     the library knows matches it",
                    describe::ty_json(program, base),
                    f.qualified_name
                ));
            }
        }
        let derived = program.add_derived(derived_fn);
        let df = program.function(derived).expect("just added");
        let mut entry = describe::function_json(program, derived as usize, df);
        entry["instance_of"] = serde_json::json!(id);
        entry["type_args"] = type_args;
        let json = entry.to_string().into_bytes();
        inst.insert(key, (derived, json.clone()));
        Ok((u64::from(derived), json))
    }

    /// Ends call `call` as refused with `why` (a host reply the library
    /// cannot accept), on the path a cancel takes: its tasks are
    /// cancelled where they wait, and the call ends with the refusal however
    /// its code goes on. False when the call is unknown or already finished.
    /// Checks type argument `i` (`name`, `ty`) of an instantiation against
    /// one bound of its parameter, with the other type arguments `tys`
    /// substituted into the bound. Asks the runtime, which proves the
    /// interface (and its associated-type pins) as BAML code's `implements`
    /// does. A bound the library cannot build at run time (an interface or
    /// a part with no run-time object) is not checked.
    fn check_bound(
        &self,
        i: usize,
        name: &str,
        ty: &Ty,
        bound: &crate::program::Bound,
        tys: &[Ty],
    ) -> Result<(), String> {
        use baml_type::{Name, RealizedTy};
        let program = &self.program;
        let Some(RealizedTy::Interface(head, _, _)) = program.realized(&bound.iface) else {
            return Ok(());
        };
        let realize = |t: &Ty| program.realized(&Program::substitute(t, tys));
        let args: Option<Vec<_>> = bound.args.iter().map(realize).collect();
        let assoc: Option<Vec<_>> = bound
            .assoc
            .iter()
            .map(|(n, t)| realize(t).map(|r| (Name::new(n), r)))
            .collect();
        let (Some(args), Some(assoc), Some(subject)) = (args, assoc, program.realized(ty)) else {
            return Ok(());
        };
        let iface = RealizedTy::Interface(head, args.into(), assoc.into());
        let shown_iface = iface.to_string();
        let shown_subject = subject.to_string();
        let holds = self
            .engine
            .on_guest(|w| {
                // SAFETY: on this thread's guest worker, on its own stack.
                unsafe { crate::engine::type_implements(w, subject, iface) }
            })
            .ok_or("no worker is free to check the type argument's bounds; try again")?;
        if holds {
            Ok(())
        } else {
            Err(format!(
                "type argument {i} (`{name}`): `{shown_subject}` does not satisfy the bound \
                 `{name} extends {shown_iface}`"
            ))
        }
    }

    pub fn refuse_call(&self, call: u64, why: crate::engine::Refusal) -> bool {
        let Some(_active) = self.enter() else {
            return false;
        };
        let ctl = lock(&self.running).get(&call).map(|e| Arc::clone(&e.ctl));
        ctl.is_some_and(|c| c.refuse(&self.engine, why))
    }

    /// Keeps a `call_sync` result (or host call arguments) that did not fit,
    /// with the holds on the host values it names.
    pub fn keep(&self, id: u64, bytes: Vec<u8>, holds: Holds) {
        let old = lock(&self.kept).insert(id, (bytes, holds));
        drop(old);
    }

    /// `baml_lib_take`: `Some(Ok(len))` copied, `Some(Err(len))` too small.
    pub fn take(&self, id: u64, out: &mut [u8]) -> Option<Result<usize, usize>> {
        let mut k = lock(&self.kept);
        let (bytes, _) = k.get(&id)?;
        if bytes.len() > out.len() {
            return Some(Err(bytes.len()));
        }
        let (bytes, holds) = k.remove(&id).expect("present");
        // The holds go after the lock: a last one posts a dropped event.
        drop(k);
        out[..bytes.len()].copy_from_slice(&bytes);
        drop(holds);
        Some(Ok(bytes.len()))
    }

    /// Reports what a scan found in accepted bytes the library will not
    /// decode: each host value token as `HOST_VALUE_DROPPED`, each host
    /// function id as `HOST_FN_DROPPED`, for `call` (README, "Host values").
    fn report_tokens(&self, found: &scan::Found, call: u64) {
        for &t in &found.host_values {
            self.events.host_value_dropped(call, t);
        }
        for &f in &found.host_fns {
            self.events.host_fn_dropped(call, f);
        }
    }

    fn report_unread_args(&self, call: u64, target_kind: u32, args: &[u8]) {
        if target_kind == TARGET_EXPORT || target_kind == TARGET_CALLABLE {
            let found = scan::slot_seq(args);
            self.report_tokens(&found, call);
        }
    }

    fn report_unread_target_args(&self, call: u64, target: &Target, args: &[u8]) {
        if !matches!(target, Target::Future(..)) {
            let found = scan::slot_seq(args);
            self.report_tokens(&found, call);
        }
    }

    fn capture_call(&self, target: &Target, args: &[u8], cancel_tokens: &[u64]) -> CapturedHandles {
        let mut ids = match target {
            Target::Export(_) | Target::Callable(_) => scan::slot_seq(args).handles,
            Target::Future(h) => vec![*h],
        };
        if let Target::Callable(h) = target {
            ids.push(*h);
        }
        ids.extend_from_slice(cancel_tokens);
        self.handles.capture(&ids)
    }

    /// Routes a finished call's result to its waiter or the event queue.
    fn deliver(
        &self,
        call: u64,
        ctl: &CallCtl,
        delivery: Delivery,
        (status, bytes, holds): (Status, Vec<u8>, Holds),
    ) {
        self.in_flight.fetch_sub(1, Ordering::AcqRel);
        // The call is over: its deadline entry goes now, not when it is due,
        // and its host value objects are no longer rooted for it.
        self.deadlines.disarm(ctl);
        self.call_host_values.forget(call);
        let cut = ctl.effective_cause() != CAUSE_NONE;
        match delivery {
            Delivery::Waiter(slot) => slot.fill(status, bytes, holds, cut),
            Delivery::Queue => {
                lock(&self.running).remove(&call);
                if cut {
                    self.forget_event_replies(call);
                }
                self.events
                    .push(Event::finished_held(call, status, bytes, holds));
            }
        }
    }
}

/// Points where debug builds can sleep, to widen races in tests.
#[derive(Clone, Copy)]
pub enum DebugPoint {
    /// In `cancel` and the reply functions, once they hold their target.
    Race = 0,
    /// When a call starts decoding its arguments.
    Decode = 1,
    /// On the call's worker, just before the call starts (a cancel or a
    /// deadline meanwhile ends it before it starts).
    Start = 2,
}

/// Debug builds only: sleeps the microseconds named by
/// `BAML_LIB_DEBUG_DELAY_{RACE,DECODE,START}_US` (read once). Compiled out of
/// release builds.
#[allow(clippy::missing_const_for_fn)]
pub fn debug_delay(point: DebugPoint) {
    #[cfg(debug_assertions)]
    {
        static DELAYS: std::sync::OnceLock<[u64; 3]> = std::sync::OnceLock::new();
        let d = DELAYS.get_or_init(|| {
            let read = |name: &str| {
                std::env::var(name)
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0)
            };
            [
                read("BAML_LIB_DEBUG_DELAY_RACE_US"),
                read("BAML_LIB_DEBUG_DELAY_DECODE_US"),
                read("BAML_LIB_DEBUG_DELAY_START_US"),
            ]
        })[point as usize];
        if d != 0 {
            thread::sleep(Duration::from_micros(d));
        }
    }
    #[cfg(not(debug_assertions))]
    let _ = point;
}

/// Debug builds only: a Rust panic in the library's own code inside a call
/// body, for calls of the function named by `BAML_LIB_DEBUG_PANIC_DECODE`
/// (while decoding) or `BAML_LIB_DEBUG_PANIC_FINISH` (while reporting the
/// end), read once. Tests check the call ends Refused and nothing else breaks.
#[allow(clippy::missing_const_for_fn)]
fn debug_panic(finish: bool, func: &str) {
    #[cfg(debug_assertions)]
    {
        static NAMES: std::sync::OnceLock<[Option<String>; 2]> = std::sync::OnceLock::new();
        let names = NAMES.get_or_init(|| {
            [
                std::env::var("BAML_LIB_DEBUG_PANIC_DECODE").ok(),
                std::env::var("BAML_LIB_DEBUG_PANIC_FINISH").ok(),
            ]
        });
        assert!(
            names[usize::from(finish)].as_deref() != Some(func),
            "debug panic in `{func}`"
        );
    }
    #[cfg(not(debug_assertions))]
    let _ = (finish, func);
}

/// The status of a call that a cause ended, whatever its task did after. A
/// host reply that broke the function type (a contract violation) ends it
/// Panicked with `baml.panics.HostContractViolation`; any other refusal ends
/// it Refused with the message.
fn ended_by(cause: u32, ctl: &CallCtl) -> Option<(Status, Vec<u8>, Holds)> {
    match cause {
        CAUSE_CANCELLED => Some((Status::Cancelled, Vec::new(), Vec::new())),
        CAUSE_TIMED_OUT => Some((Status::TimedOut, Vec::new(), Vec::new())),
        CAUSE_REFUSED => {
            let r = ctl.refusal();
            Some(if r.violation {
                let bytes =
                    contract_violation(&r.message, r.class_name.as_deref(), r.language.as_deref());
                (Status::Panicked, bytes, Vec::new())
            } else {
                (Status::Refused, r.message.into_bytes(), Vec::new())
            })
        }
        _ => None,
    }
}

/// One call, as the engine runs it. Plain data: no BAML values.
/// What a call runs.
enum Target {
    /// An exported function: typed arguments and result.
    Export(FuncId),
    /// A function value by handle; its exact signature is read from the live
    /// heap object on the worker (`callable_realized_ty`).
    Callable(u64),
    /// A `Future` handle awaited via `baml_lib_future_await`.
    Future(u64),
}

struct CallReq {
    /// Weak: a task parked at shutdown is never resumed, so the call body on
    /// its stack is never dropped; a strong reference would keep the whole
    /// library (engine, scheduler, heap) alive for ever.
    lib: Weak<Library>,
    call: u64,
    target: Target,
    /// The function value's entry, found on the worker when the call starts.
    entry: Option<TrampolineFn>,
    /// Handles of the cancel tokens passed with the call (a call option).
    cancel_tokens: Vec<u64>,
    args: Vec<u8>,
    ctl: Arc<CallCtl>,
    /// Taken when the result is delivered; still set in `Drop` means the
    /// call never finished normally (a panic in `finish`, or shutdown).
    delivery: Option<Delivery>,
    /// `GcHandle`s captured at submit time so host releases after submit do
    /// not invalidate accepted frames.
    captured: Option<CapturedHandles>,
    /// The arguments were decoded (or refused while decoding): a call that
    /// ends without decoding them reports their tokens instead.
    args_read: bool,
}

impl CallReq {
    /// Releases captured `GcHandle`s, and reports argument tokens if they were
    /// never decoded (cancelled, timed out or refused first, or dropped).
    fn settle_args(&mut self) {
        drop(self.captured.take());
        if std::mem::replace(&mut self.args_read, true) {
            return;
        }
        let Some(lib) = self.lib.upgrade() else {
            return;
        };
        if lib.stopped.load(Ordering::SeqCst) {
            // Objects alive at shutdown send no dropped events.
            return;
        }
        lib.report_unread_target_args(self.call, &self.target, &self.args);
    }

    /// The function's name, for the debug hooks.
    fn debug_name(&self, lib: &Library) -> Option<String> {
        match self.target {
            Target::Export(f) => lib.program.function(f).map(|f| f.name.clone()),
            Target::Callable(_) | Target::Future(_) => None,
        }
    }

    /// Status, bytes and holds of a finished call (README, "Results").
    fn status_of(&self, lib: &Library, cx: &mut Cx, outcome: Outcome) -> (Status, Vec<u8>, Holds) {
        let program = &lib.program;
        let cause = self.ctl.effective_cause();
        let mut enc = Encoder {
            worker: cx.worker(),
            program,
            handles: &lib.handles,
            realized_types: &lib.realized_types,
        };
        let refused = |why: String| (Status::Refused, why.into_bytes(), Vec::new());
        // A refused host reply ends the call whatever its code did after.
        if cause == CAUSE_REFUSED
            && let Some(end) = ended_by(cause, &self.ctl)
        {
            return end;
        }
        match outcome {
            Outcome::CancelledBeforeStart => {
                ended_by(cause, &self.ctl).unwrap_or((Status::Cancelled, Vec::new(), Vec::new()))
            }
            // A cancel that reached the call before its arguments were
            // refused still ends it Cancelled.
            Outcome::Refused(why) => ended_by(cause, &self.ctl).unwrap_or_else(|| refused(why)),
            Outcome::Returned(v) => {
                let mut out = Vec::new();
                match enc.ref_value_held(v, &mut out) {
                    Ok(holds) => (Status::Returned, out, holds),
                    Err(e) => refused(format!("cannot copy the result: {e}")),
                }
            }
            // The cancellation a cause raised where the code waited ended it.
            Outcome::Threw {
                cancelled: true, ..
            } if cause != CAUSE_NONE => {
                ended_by(cause, &self.ctl).unwrap_or((Status::Cancelled, Vec::new(), Vec::new()))
            }
            Outcome::Threw { value, context, .. } => {
                let kind = classify_thrown(value);
                if let ThrownKind::Exited(code) = kind {
                    return (Status::Exited, code.to_le_bytes().to_vec(), Vec::new());
                }
                let mut out = Vec::new();
                match enc.thrown_held(value, &mut out) {
                    Ok(holds) => {
                        crate::encode::encode_stack_trace(context, &mut out);
                        (
                            if kind == ThrownKind::Panicked {
                                Status::Panicked
                            } else {
                                Status::Threw
                            },
                            out,
                            holds,
                        )
                    }
                    Err(e) => refused(format!("cannot copy the thrown value: {e}")),
                }
            }
        }
    }
}

impl Drop for CallReq {
    fn drop(&mut self) {
        self.settle_args();
        let Some(delivery) = self.delivery.take() else {
            return;
        };
        let lib = self.lib.upgrade();
        if lib
            .as_ref()
            .is_none_or(|l| l.stopped.load(Ordering::SeqCst))
        {
            // Shutdown: only a blocked `call_sync` thread hears about it.
            if let Delivery::Waiter(slot) = delivery {
                slot.shut_down();
            }
            return;
        }
        lib.expect("checked above").deliver(
            self.call,
            &self.ctl,
            delivery,
            (
                Status::Refused,
                b"the library failed while running this call".to_vec(),
                Vec::new(),
            ),
        );
    }
}

impl CallBody for CallReq {
    fn call_id(&self) -> u64 {
        self.call
    }

    fn trampoline(&self) -> TrampolineFn {
        self.entry.expect("set when the arguments were decoded")
    }

    fn decode(
        &mut self,
        cx: &mut Cx,
        args: &mut Vec<Value>,
        type_args: &mut Vec<Value>,
    ) -> Result<(), String> {
        let lib = self.lib.upgrade().ok_or("the library is shutting down")?;
        let resolve_captured =
            |worker: &bex2_embed::heap::OSWorker, cap: Option<&CapturedHandles>, id: u64| {
                let gc_handle = match cap {
                    Some(c) => c.get(id)?.clone(),
                    None => lib.handles.resolve(id)?,
                };
                let val = worker.resolve_root(&gc_handle);
                drop(gc_handle);
                Some(val)
            };
        // Cancel tokens first (their arguments, still unread, are reported
        // if this refuses the call).
        if !self.cancel_tokens.is_empty() {
            let mut tokens = Vec::with_capacity(self.cancel_tokens.len());
            for &h in &self.cancel_tokens {
                let v =
                    resolve_captured(cx.worker(), self.captured.as_ref(), h).ok_or_else(|| {
                        format!("call options: cancel token handle {h:#x} was released")
                    })?;
                let is_token = crate::encode::class_of(v).is_some_and(|c| {
                    crate::encode::qualified_class_name(c) == "baml.spawn.CancelToken"
                });
                let inner = is_token
                    .then(|| cancel_token_of(v))
                    .flatten()
                    .ok_or_else(|| {
                        format!("call options: handle {h:#x} is not a baml.spawn.CancelToken")
                    })?;
                tokens.push(inner);
            }
            if !self.ctl.link_tokens(&lib.engine, tokens) {
                return Err(
                    "cancelled before it started: a cancel token passed with it had fired"
                        .to_string(),
                );
            }
        }
        debug_delay(DebugPoint::Decode);
        if cfg!(debug_assertions)
            && let Some(name) = self.debug_name(&lib)
        {
            debug_panic(false, &name);
        }
        // For `TARGET_CALLABLE`, validate the callable handle and extract its
        // exact runtime signature BEFORE marking `args_read = true`, so unread
        // argument tokens/host_fns are properly reported on refusal.
        let callable_fn_ty = if let Target::Callable(handle) = self.target {
            let value = resolve_captured(cx.worker(), self.captured.as_ref(), handle)
                .ok_or("the function value's handle was released before the call started")?;
            if handle_kind_of_value(value) != Some(handle_kind::FUNCTION) {
                return Err(format!("handle {handle:#x} does not name a function"));
            }
            let realized = bex2_runtime::reflect::callable_realized_ty(cx.worker(), value);
            let fn_ty = realized
                .as_ref()
                .and_then(|r| lib.program.ty_of_type_value(r).ok())
                .and_then(|ty| match ty {
                    Ty::Function(f) if f.exact() => Some(*f),
                    _ => None,
                })
                .ok_or_else(|| {
                    "this function value's type is not known exactly, so the library cannot \
                     check its arguments"
                        .to_string()
                })?;
            Some(fn_ty)
        } else {
            None
        };
        self.args_read = true;
        let inputs = Inputs {
            program: &lib.program,
            handles: &lib.handles,
            call_host_values: &lib.call_host_values,
            call: self.call,
            captured: self.captured.as_ref(),
        };
        let r = match &self.target {
            Target::Export(func) => {
                let f = lib.program.function(*func).ok_or("unknown function")?;
                if let Some(vm) = &f.virtual_method {
                    let crate::program::RuntimeType::Interface(iface_ptr) =
                        lib.program.type_def(vm.iface_id).runtime
                    else {
                        return Err(format!(
                            "virtual interface `{}` has no runtime object",
                            lib.program.type_def(vm.iface_id).qualified_name
                        ));
                    };
                    decode_arguments(&inputs, cx, *func, &self.args, args)?;
                    if args.is_empty() {
                        return Err(format!(
                            "virtual interface method `{}` requires a receiver argument",
                            f.qualified_name
                        ));
                    }
                    let all_fixed_tys = f.fixed_type_args().unwrap_or(&[]);
                    let iface_arity = vm.iface_arity as usize;
                    if all_fixed_tys.len() < iface_arity {
                        return Err(format!(
                            "virtual interface method `{}` missing interface type arguments",
                            f.qualified_name
                        ));
                    }
                    let resolved_entry = bex2_embed::heap::Worker::new(cx.worker())
                        .with_root_scope(|scope| {
                            let arg_roots: Vec<_> = args.iter().map(|&v| scope.push(v)).collect();
                            let mut fixed_roots = Vec::with_capacity(all_fixed_tys.len());
                            for t in all_fixed_tys {
                                let realized = lib.program.realized(t).ok_or_else(|| {
                                    "a virtual method type argument cannot be realized".to_string()
                                })?;
                                let obj = scope.worker().type_of(realized);
                                let v = bex2_embed::heap::Worker::type_value(obj);
                                fixed_roots.push(scope.push(v));
                            }
                            let live_recv = scope.get(arg_roots[0]);
                            let iface_vals: Vec<Value> = fixed_roots[..iface_arity]
                                .iter()
                                .map(|&r| scope.get(r))
                                .collect();
                            let mut frame_buf = [Value::NULL; 16];
                            let mut vframe = bex2_abi::VirtualFrameArgs {
                                count: 0,
                                appended: 0,
                                spilled: bex2_heap_types::AbiSlot::new(std::ptr::null()),
                            };
                            let w_raw = scope.worker().raw_mut();
                            let entry_ptr = unsafe {
                                bex2_runtime::ops::resolve_virtual_trampoline(
                                    w_raw,
                                    live_recv,
                                    Some(iface_ptr),
                                    if iface_vals.is_empty() {
                                        std::ptr::null()
                                    } else {
                                        iface_vals.as_ptr()
                                    },
                                    iface_vals.len(),
                                    vm.method_idx,
                                    frame_buf.as_mut_ptr(),
                                    frame_buf.len(),
                                    &raw mut vframe,
                                )
                            };
                            if w_raw.has_exception() || entry_ptr.is_null() {
                                if w_raw.has_exception() {
                                    let _ = w_raw.take_exception();
                                }
                                return Err(format!(
                                    "virtual dispatch failed for `{}`",
                                    f.qualified_name
                                ));
                            }
                            // Re-read args from roots in case GC ran during resolution.
                            for (dst, r) in args.iter_mut().zip(&arg_roots) {
                                *dst = scope.get(*r);
                            }
                            let n_frame = vframe.count as usize;
                            if n_frame <= frame_buf.len() {
                                type_args.extend_from_slice(&frame_buf[..n_frame]);
                            } else {
                                let spilled_ptr: *const Value = *vframe.spilled;
                                if spilled_ptr.is_null() {
                                    return Err(format!(
                                        "virtual dispatch spilled frame was null for `{}`",
                                        f.qualified_name
                                    ));
                                }
                                for i in 0..n_frame {
                                    type_args.push(unsafe { *spilled_ptr.add(i) });
                                }
                            }
                            for &r in &fixed_roots[iface_arity..] {
                                type_args.push(scope.get(r));
                            }
                            let entry: TrampolineFn = unsafe { std::mem::transmute(entry_ptr) };
                            Ok::<TrampolineFn, String>(entry)
                        })?;
                    self.entry = Some(resolved_entry);
                    Ok(())
                } else {
                    self.entry = Some(f.trampoline);
                    match f.fixed_type_args() {
                        None => decode_arguments(&inputs, cx, *func, &self.args, args),
                        Some(tys) => {
                            let id = *func;
                            if lib.type_roots.get(id).is_none() {
                                let made: Vec<Value> = bex2_embed::heap::Worker::new(cx.worker())
                                    .with_root_scope(|scope| {
                                    let mut vals = Vec::with_capacity(tys.len());
                                    for t in tys {
                                        let realized =
                                            lib.program.realized(t).ok_or_else(|| {
                                                "a type argument cannot be realized".to_string()
                                            })?;
                                        let obj = scope.worker().type_of(realized);
                                        let v = bex2_embed::heap::Worker::type_value(obj);
                                        vals.push(scope.push(v));
                                    }
                                    Ok::<Vec<Value>, String>(
                                        vals.into_iter().map(|r| scope.get(r)).collect(),
                                    )
                                })?;
                                lib.type_roots.insert(id, made);
                            }
                            decode_arguments(&inputs, cx, *func, &self.args, args)?;
                            if let Some(vals) = lib.type_roots.get(id) {
                                type_args.extend(vals);
                            }
                            Ok(())
                        }
                    }
                }
            }
            Target::Callable(handle) => {
                let handle = *handle;
                let fn_ty = callable_fn_ty.expect("validated above");
                decode_callable_arguments(&inputs, cx, &fn_ty, &self.args, args).and_then(|()| {
                    // Re-resolve after the last allocation of decoding so the
                    // value reflects any GC relocation.
                    let value = resolve_captured(cx.worker(), self.captured.as_ref(), handle)
                        .ok_or(
                            "the function value's handle was released before the call started",
                        )?;
                    let (entry, first) = callable_entry(value)?;
                    type_args.extend(bex2_embed::heap::Worker::callable_type_args(value));
                    if let Some(first) = first {
                        args.insert(0, first);
                    }
                    self.entry = Some(entry);
                    Ok(())
                })
            }
            Target::Future(handle) => {
                let value = resolve_captured(cx.worker(), self.captured.as_ref(), *handle)
                    .ok_or("the future handle was released before await started")?;
                if Worker::layout(value) != Some(bex2_embed::heap::ObjectLayout::Future) {
                    return Err("handle does not name a future".to_string());
                }
                args.clear();
                args.push(value);
                self.entry = Some(Worker::await_future_trampoline);
                Ok(())
            }
        };
        // Decoded or refused: the values are in the argument slots (or gone),
        // so drop the captured `GcHandle`s now.
        drop(self.captured.take());
        r
    }

    fn finish(mut self: Box<Self>, cx: &mut Cx, outcome: Outcome) {
        // Arguments never decoded (cancelled, timed out or refused first).
        self.settle_args();
        let Some(lib) = self.lib.upgrade() else {
            // The library is gone (cannot happen while a worker runs this,
            // shutdown joins the workers first); nothing to deliver to.
            drop(self.delivery.take());
            return;
        };
        if cfg!(debug_assertions)
            && let Some(name) = self.debug_name(&lib)
        {
            debug_panic(true, &name);
        }
        let end = self.status_of(&lib, cx, outcome);
        if let Some(delivery) = self.delivery.take() {
            lib.deliver(self.call, &self.ctl, delivery, end);
        }
    }

    fn ctl(&self) -> &Arc<CallCtl> {
        &self.ctl
    }
}

/// A function value's entry and the value that goes before its arguments,
/// as compiled code calls it (`baml_cranelift` `lower_indirect_call`): a
/// closure gets itself, a bound method its receiver, a raw or realized
/// function nothing. On a worker, with no allocation until the call.
fn callable_entry(v: Value) -> Result<(TrampolineFn, Option<Value>), String> {
    Worker::callable_entry(v)
        .ok_or_else(|| "the handle does not name a function the library can call".to_string())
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
        // SAFETY: one byte from a valid buffer to our own pipe; a full pipe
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn router_releases_issued_handles_when_library_is_gone() {
        let mut worker = bex2_abi::OSWorker::with_initial_heap_size(
            0,
            bex2_heap::StackMaps::empty(),
            std::ptr::null(),
            64 * 1024,
        );
        let handles = Arc::new(HandleTable::new(9));
        let v = worker.alloc_string_val("rejected-host-call-handle-release-test");
        let h1 = handles.issue_value(&mut worker, v).unwrap();
        let h2 = handles.issue_value(&mut worker, v).unwrap();
        assert_eq!(h1, h2);
        assert_eq!((handles.strong_count(), handles.counts()), (1, 2));

        let router = Router {
            lib: Weak::new(),
            handles: Arc::clone(&handles),
        };
        let slot = Arc::new(ReplySlot::new_for_test(Arc::clone(&handles), 1));
        assert_eq!(
            router.post_host_call(1, 7, Vec::new(), vec![h1, h2], slot),
            0
        );
        assert_eq!((handles.strong_count(), handles.counts()), (0, 0));
    }
}
