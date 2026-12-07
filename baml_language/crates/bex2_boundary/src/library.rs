//! The library's state: calls in flight, the event queue and its wake pipe,
//! sync slots, host-call routing, kept results.
//!
//! **Seam.** Track B owns this file and `abi.rs` (the outer half). It calls
//! the inner half only through `decode::decode_arguments` /
//! `decode_callable_arguments`, `encode::{Encoder, classify_thrown}`,
//! `handles::HandleTable`, `program::Program`, `describe`, `hostfn` and the
//! runtime only through `engine`.
//!
//! Phase 0 is deliberately thin: no deadlines, no handle pins, no host
//! value / host function drop counting, no `max_calls` refusal, no stats
//! beyond a few counters. The old `library.rs` (2d7a79548e) is the
//! reference for all of them; they port unchanged on top of this seam.

use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc, Condvar, Mutex, Weak,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
};

use bex2_abi::TrampolineFn;
use bex2_heap_types::Value;

use crate::{
    decode::{Inputs, decode_arguments},
    describe,
    encode::{Encoder, ThrownKind, classify_thrown},
    engine::{CallBody, CallCtl, Cx, Engine, Outcome, ProgramTables},
    handles::HandleTable,
    hostfn::{HostRegistry, HostSink, ReplySlot},
    manifest::Manifest,
    program::{FuncId, Program},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Status {
    Returned = 0,
    Threw = 1,
    Panicked = 2,
    Exited = 3,
    Cancelled = 4,
    TimedOut = 5,
    Refused = 6,
}

pub const TARGET_EXPORT: u32 = 0;
pub const TARGET_CALLABLE: u32 = 1;

pub const EVENT_FINISHED: u32 = 1;
pub const EVENT_HOST_CALL: u32 = 2;

/// Cancel causes (`CallCtl::cause`).
pub const CAUSE_CANCELLED: u32 = 1;
pub const CAUSE_TIMED_OUT: u32 = 2;

pub struct Event {
    pub call: u64,
    pub kind: u32,
    pub status: Status,
    pub bytes: Vec<u8>,
    pub reply: u64,
    pub host_fn: u64,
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

impl Event {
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

/// The event queue and its wake pipe.
pub struct EventSink {
    events: Mutex<VecDeque<Event>>,
    wake: WakePipe,
}

impl EventSink {
    pub fn push(&self, ev: Event) {
        let mut q = self.events.lock().unwrap();
        let was_empty = q.is_empty();
        q.push_back(ev);
        if was_empty {
            self.wake.signal();
        }
    }

    /// Pops the next event when its bytes fit `out`. `Ok(None)`: no event.
    /// `Err(header)`: too small; the event stays queued.
    pub fn next(&self, out: &mut [u8]) -> Result<Option<EventHeader>, EventHeader> {
        let mut q = self.events.lock().unwrap();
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

    pub fn len(&self) -> usize {
        self.events.lock().unwrap().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// A host call handed to a `call_sync` / `reply_sync` thread.
pub struct HostCallMsg {
    pub call: u64,
    pub reply: u64,
    pub host_fn: u64,
    pub bytes: Vec<u8>,
}

/// What a sync waiter gets back.
pub enum SyncOutcome {
    Finished {
        call: u64,
        status: Status,
        bytes: Vec<u8>,
    },
    HostCall(HostCallMsg),
}

#[derive(Default)]
struct SyncState {
    result: Option<(Status, Vec<u8>)>,
    host_calls: VecDeque<HostCallMsg>,
}

/// Where a `call_sync`'s result and host calls go.
#[derive(Default)]
pub struct SyncSlot {
    state: Mutex<SyncState>,
    cv: Condvar,
}

impl SyncSlot {
    fn fill(&self, status: Status, bytes: Vec<u8>) {
        let mut st = self.state.lock().unwrap();
        if st.result.is_none() {
            st.result = Some((status, bytes));
        }
        self.cv.notify_all();
    }
}

struct CallEntry {
    ctl: Arc<CallCtl>,
    sync: Option<Arc<SyncSlot>>,
}

struct ReplyEntry {
    slot: Arc<ReplySlot>,
    call: u64,
    sync: bool,
}

#[derive(Clone, Copy, Debug)]
pub enum ReplyError {
    Unknown,
    Wrong,
}

pub struct Library {
    pub engine: Arc<Engine>,
    pub program: Arc<Program>,
    pub handles: Arc<HandleTable>,
    describe: Vec<u8>,
    digest: [u8; 32],
    pub events: Arc<EventSink>,
    calls: Mutex<HashMap<u64, CallEntry>>,
    next_call: AtomicU64,
    kept: Mutex<HashMap<u64, Vec<u8>>>,
    replies: Mutex<HashMap<u64, ReplyEntry>>,
    next_reply: AtomicU64,
    pub generation: u64,
    sync_inline: AtomicUsize,
    sync_submitted: AtomicUsize,
}

static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Routes host calls back into the library (weak: closures can outlive it).
struct Router(Weak<Library>);

impl HostSink for Router {
    fn post_host_call(&self, call: u64, host_fn: u64, args: Vec<u8>, slot: Arc<ReplySlot>) -> u64 {
        let Some(lib) = self.0.upgrade() else {
            return 0;
        };
        lib.post_host_call(call, host_fn, args, slot)
    }
}

impl Library {
    /// Starts the runtime and builds the program model.
    pub fn start(
        tables: ProgramTables,
        export_table: &'static bex2_abi::ExportTable,
        manifest_bytes: &[u8],
        workers: usize,
    ) -> Result<Arc<Self>, String> {
        let manifest = Manifest::parse(manifest_bytes)?;
        let engine = Engine::start(tables, workers)?;
        // SAFETY: program init ran, so the export table's types are patched.
        let program = match unsafe { Program::new(export_table, &manifest) } {
            Ok(p) => Arc::new(p),
            Err(e) => {
                engine.shutdown();
                return Err(e);
            }
        };
        let describe_json = describe::describe(&program);
        let digest = describe::interface_digest(&describe_json);
        let wake = WakePipe::new()?;
        let generation = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
        let handles = Arc::new(HandleTable::new(generation as u16));
        let lib = Arc::new(Self {
            engine,
            program: Arc::clone(&program),
            handles: Arc::clone(&handles),
            describe: describe_json.to_string().into_bytes(),
            digest,
            events: Arc::new(EventSink {
                events: Mutex::new(VecDeque::new()),
                wake,
            }),
            calls: Mutex::new(HashMap::new()),
            next_call: AtomicU64::new(1),
            kept: Mutex::new(HashMap::new()),
            replies: Mutex::new(HashMap::new()),
            next_reply: AtomicU64::new(1),
            generation,
            sync_inline: AtomicUsize::new(0),
            sync_submitted: AtomicUsize::new(0),
        });
        HostRegistry::install(program, handles, Arc::new(Router(Arc::downgrade(&lib))));
        Ok(lib)
    }

    pub fn stop(&self) {
        HostRegistry::uninstall();
        self.engine.shutdown();
        let calls: Vec<CallEntry> = self.calls.lock().unwrap().drain().map(|(_, e)| e).collect();
        for e in calls {
            if let Some(s) = e.sync {
                s.fill(Status::Cancelled, Vec::new());
            }
        }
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

    pub fn stats(&self) -> Vec<u8> {
        serde_json::json!({
            "calls_in_flight": self.calls.lock().unwrap().len(),
            "sync_inline": self.sync_inline.load(Ordering::Relaxed),
            "sync_submitted": self.sync_submitted.load(Ordering::Relaxed),
            "events_queued": self.events.len(),
            "results_kept": self.kept.lock().unwrap().len(),
            "host_calls_waiting": self.replies.lock().unwrap().len(),
            "handles": self.handles.len(),
            "generation": self.generation,
        })
        .to_string()
        .into_bytes()
    }

    fn new_call(
        self: &Arc<Self>,
        func: FuncId,
        args: &[u8],
        sync: Option<Arc<SyncSlot>>,
    ) -> (u64, Box<CallReq>) {
        let call = self.next_call.fetch_add(1, Ordering::Relaxed);
        let ctl = Arc::new(CallCtl::default());
        self.calls.lock().unwrap().insert(
            call,
            CallEntry {
                ctl: Arc::clone(&ctl),
                sync: sync.clone(),
            },
        );
        let req = Box::new(CallReq {
            lib: Arc::clone(self),
            call,
            func,
            args: args.to_vec(),
            ctl,
            sync,
        });
        (call, req)
    }

    /// `baml_lib_call`. Returns the call id; the result arrives as an event.
    pub fn call(
        self: &Arc<Self>,
        target_kind: u32,
        target: u64,
        args: &[u8],
        _timeout_ms: u64,
    ) -> u64 {
        match self.check_target(target_kind, target) {
            Ok(func) => {
                let (call, req) = self.new_call(func, args, None);
                self.engine.submit(req);
                call
            }
            Err(why) => {
                let call = self.next_call.fetch_add(1, Ordering::Relaxed);
                self.events.push(Event {
                    call,
                    kind: EVENT_FINISHED,
                    status: Status::Refused,
                    bytes: why.into_bytes(),
                    reply: 0,
                    host_fn: 0,
                });
                call
            }
        }
    }

    fn check_target(&self, target_kind: u32, target: u64) -> Result<FuncId, String> {
        if target_kind != TARGET_EXPORT {
            return Err(format!(
                "target kind {target_kind} is not in the phase 0 skeleton"
            ));
        }
        let id = u32::try_from(target).map_err(|_| format!("unknown function id {target}"))?;
        self.program
            .function(id)
            .map(|_| id)
            .ok_or_else(|| format!("unknown function id {target}"))
    }

    /// `baml_lib_call_sync`.
    pub fn call_sync(
        self: &Arc<Self>,
        target_kind: u32,
        target: u64,
        args: &[u8],
        _timeout_ms: u64,
    ) -> SyncOutcome {
        let func = match self.check_target(target_kind, target) {
            Ok(f) => f,
            Err(why) => {
                return SyncOutcome::Finished {
                    call: self.next_call.fetch_add(1, Ordering::Relaxed),
                    status: Status::Refused,
                    bytes: why.into_bytes(),
                };
            }
        };
        let slot = Arc::new(SyncSlot::default());
        let (call, req) = self.new_call(func, args, Some(Arc::clone(&slot)));
        let may_wait = self.program.function(func).is_none_or(|f| f.may_wait);
        if may_wait {
            self.sync_submitted.fetch_add(1, Ordering::Relaxed);
            self.engine.submit(req);
        } else {
            self.sync_inline.fetch_add(1, Ordering::Relaxed);
            self.engine.run_inline(req);
        }
        Self::wait_sync(call, &slot)
    }

    fn wait_sync(call: u64, slot: &SyncSlot) -> SyncOutcome {
        let mut st = slot.state.lock().unwrap();
        loop {
            if let Some(msg) = st.host_calls.pop_front() {
                return SyncOutcome::HostCall(msg);
            }
            if let Some((status, bytes)) = st.result.take() {
                return SyncOutcome::Finished {
                    call,
                    status,
                    bytes,
                };
            }
            st = slot.cv.wait(st).unwrap();
        }
    }

    /// `baml_lib_reply_sync`: answers, then keeps waiting for that call.
    pub fn reply_sync(
        &self,
        reply: u64,
        status: u32,
        bytes: &[u8],
    ) -> Result<SyncOutcome, ReplyError> {
        let entry = self.take_reply(reply, true)?;
        let _ = entry.slot.answer(status, bytes.to_vec());
        let slot = self
            .calls
            .lock()
            .unwrap()
            .get(&entry.call)
            .and_then(|e| e.sync.clone());
        match slot {
            Some(s) => Ok(Self::wait_sync(entry.call, &s)),
            None => Err(ReplyError::Unknown),
        }
    }

    /// `baml_lib_host_reply`.
    pub fn host_reply(&self, reply: u64, status: u32, bytes: &[u8]) -> Result<(), ReplyError> {
        let entry = self.take_reply(reply, false)?;
        if entry.slot.answer(status, bytes.to_vec()) {
            Ok(())
        } else {
            Err(ReplyError::Unknown)
        }
    }

    fn take_reply(&self, reply: u64, sync: bool) -> Result<ReplyEntry, ReplyError> {
        let mut r = self.replies.lock().unwrap();
        match r.get(&reply) {
            None => Err(ReplyError::Unknown),
            Some(e) if e.sync != sync => Err(ReplyError::Wrong),
            Some(_) => Ok(r.remove(&reply).expect("present")),
        }
    }

    fn post_host_call(&self, call: u64, host_fn: u64, args: Vec<u8>, slot: Arc<ReplySlot>) -> u64 {
        let reply = self.next_reply.fetch_add(1, Ordering::Relaxed);
        let sync_slot = self
            .calls
            .lock()
            .unwrap()
            .get(&call)
            .and_then(|e| e.sync.clone());
        // A sync call whose result is not out yet gets its host calls on its thread.
        let to_sync = sync_slot.filter(|s| s.state.lock().unwrap().result.is_none());
        self.replies.lock().unwrap().insert(
            reply,
            ReplyEntry {
                slot,
                call,
                sync: to_sync.is_some(),
            },
        );
        match to_sync {
            Some(s) => {
                let mut st = s.state.lock().unwrap();
                st.host_calls.push_back(HostCallMsg {
                    call,
                    reply,
                    host_fn,
                    bytes: args,
                });
                s.cv.notify_all();
            }
            None => self.events.push(Event {
                call,
                kind: EVENT_HOST_CALL,
                status: Status::Returned,
                bytes: args,
                reply,
                host_fn,
            }),
        }
        reply
    }

    /// `baml_lib_cancel`.
    pub fn cancel(&self, call: u64) -> bool {
        let ctl = self
            .calls
            .lock()
            .unwrap()
            .get(&call)
            .map(|e| Arc::clone(&e.ctl));
        ctl.is_some_and(|c| c.cancel(&self.engine, CAUSE_CANCELLED))
    }

    pub fn keep(&self, id: u64, bytes: Vec<u8>) {
        self.kept.lock().unwrap().insert(id, bytes);
    }

    /// `baml_lib_take`: `Some(Ok(len))` copied, `Some(Err(len))` too small.
    pub fn take(&self, id: u64, out: &mut [u8]) -> Option<Result<usize, usize>> {
        let mut k = self.kept.lock().unwrap();
        let bytes = k.get(&id)?;
        if bytes.len() > out.len() {
            return Some(Err(bytes.len()));
        }
        let bytes = k.remove(&id).expect("present");
        out[..bytes.len()].copy_from_slice(&bytes);
        Some(Ok(bytes.len()))
    }

    fn deliver(&self, call: u64, status: Status, bytes: Vec<u8>) {
        let entry = self.calls.lock().unwrap().remove(&call);
        match entry.and_then(|e| e.sync) {
            Some(slot) => slot.fill(status, bytes),
            None => self.events.push(Event {
                call,
                kind: EVENT_FINISHED,
                status,
                bytes,
                reply: 0,
                host_fn: 0,
            }),
        }
    }
}

/// One call, as the engine runs it.
struct CallReq {
    lib: Arc<Library>,
    call: u64,
    func: FuncId,
    args: Vec<u8>,
    ctl: Arc<CallCtl>,
    #[allow(dead_code)]
    sync: Option<Arc<SyncSlot>>,
}

impl CallBody for CallReq {
    fn trampoline(&self) -> TrampolineFn {
        self.lib
            .program
            .function(self.func)
            .expect("checked at submit")
            .trampoline
    }

    fn decode(&mut self, cx: &mut Cx, args: &mut Vec<Value>) -> Result<(), String> {
        let inputs = Inputs {
            program: &self.lib.program,
            handles: &self.lib.handles,
            call: self.call,
            // seam change 1 (compile-only on track C's branch; track B's edit wins at merge)
            at: crate::handles::Accepted::NOW,
        };
        decode_arguments(&inputs, cx, self.func, &self.args, args)
    }

    fn finish(self: Box<Self>, _cx: &mut Cx, outcome: Outcome) {
        let lib = &self.lib;
        let f = lib.program.function(self.func).expect("checked at submit");
        let enc = Encoder {
            program: &lib.program,
            handles: &lib.handles,
        };
        let stopped = || {
            if self.ctl.cause.load(Ordering::Acquire) == CAUSE_TIMED_OUT {
                Status::TimedOut
            } else {
                Status::Cancelled
            }
        };
        let (status, bytes) = match outcome {
            Outcome::Returned(v) => {
                let mut out = Vec::new();
                match enc.result(&f.returns, v, &mut out) {
                    Ok(()) => (Status::Returned, out),
                    Err(e) => (
                        Status::Refused,
                        format!("cannot copy the result: {e}").into_bytes(),
                    ),
                }
            }
            Outcome::Threw {
                cancelled: true, ..
            }
            | Outcome::CancelledBeforeStart => (stopped(), Vec::new()),
            Outcome::Threw { value, .. } => {
                let kind = classify_thrown(value);
                if let ThrownKind::Exited(code) = kind {
                    (Status::Exited, code.to_le_bytes().to_vec())
                } else {
                    let mut out = Vec::new();
                    match enc.thrown(&f.throws, value, &mut out) {
                        Ok(()) => (
                            if kind == ThrownKind::Panicked {
                                Status::Panicked
                            } else {
                                Status::Threw
                            },
                            out,
                        ),
                        Err(e) => (
                            Status::Refused,
                            format!("cannot copy the thrown value: {e}").into_bytes(),
                        ),
                    }
                }
            }
            Outcome::Refused(why) => (Status::Refused, why.into_bytes()),
        };
        lib.deliver(self.call, status, bytes);
    }

    fn ctl(&self) -> &Arc<CallCtl> {
        &self.ctl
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
        // SAFETY: one byte from a valid buffer to our own pipe; EAGAIN is fine.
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
    fn signal(&self) {}
    fn drain(&self) {}
}
