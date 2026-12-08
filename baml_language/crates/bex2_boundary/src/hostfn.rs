//! Host functions called from BAML.
//!
//! The library calls
//! [`HostRegistry::install`] / `uninstall`, implements [`HostSink`] and
//! answers [`ReplySlot`]s; the decoder calls [`new_host_closure`].
//!
//! A host function passed as an argument becomes a BAML closure laid out
//! as `bex2_scheduler::alloc_rust_task_closure` lays one out, but entered
//! through the library's own `host_closure_trampoline` (aarch64 and x86-64
//! System V): like the runtime's closure trampoline it pushes a sentinel
//! anchor segment and reloads the pinned worker register, and it also
//! records the compiled caller's frame in the enclosing segment, so a
//! collection while the host function waits walks that frame correctly.
//! Its body is [`host_fn_entry`]. Its captures are the host function id, the declared signature's index, the
//! creating call's id, and a drop notice (a Rust-backed object whose payload
//! posts `HOST_FN_DROPPED` when the collector frees the closure, see
//! `hostvalue::HostFnNotice`). Compiled code calls it like any closure.
//!
//! When BAML calls it, [`host_fn_entry`]:
//! 1. encodes the arguments (self-describing, member form under a union
//!    parameter type; no heap allocation), keeping a hold on the drop notice
//!    of the function and of every host value in them, so their dropped
//!    events come after the host call that names them;
//! 2. posts the host call through [`HostSink`] (to a waiting `call_sync`
//!    thread or the event queue) and parks the task with
//!    `engine::wait_for_reply` (`task_io_wait`) until [`ReplySlot::answer`]
//!    wakes it from any thread; a cancel or a deadline ends the wait with the
//!    cancellation exception, which propagates;
//! 3. decodes the reply on the live worker against the declared function
//!    type (`decode::decode_reply`): a returned value goes to the caller, a
//!    thrown value or host error is thrown, a panic is raised marked as one.
//!
//! A reply the library cannot accept (a status other than 0 to 3, bytes that
//! do not parse, a value the declared types do not take, a host error the
//! throws type does not take, a panic that is neither a string nor a
//! `baml.panics` instance) never reaches compiled code: the running call is
//! ended through [`HostSink::refuse_call`] (as a cancel ends it; it then
//! ends Panicked with [`crate::encode::contract_violation`]'s value however
//! its code goes on), and the task gets a `baml.panics.HostContractViolation`
//! raised as a panic, which only `catch_all_panics` catches.
//!
//! Every token and host function id in a reply the library accepted gets
//! its dropped notice exactly once: from the objects the decoder makes, from
//! the decoder for what it read and did not keep, and from [`ReplySlot`] for
//! a reply nobody reads (its task stopped waiting).
//!
//! The call a host call names is the call running the code: the call whose
//! task, or a task it spawned, calls the host function, whichever call
//! created the closure. The runtime has no per-task call tag, so the library
//! keeps one: the decoder tags a call's task when it reads its arguments
//! ([`tag_running_call`]), and the scheduler's spawn hook gives every child
//! its parent's tag. A task with no tag (none can call a host function
//! today) falls back to the call that created the closure.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, RwLock},
};

use bex2_abi::{OSWorker, value_layout};
use bex2_heap_types::{
    CalleeLayout, ClassObject, ClosureObject, EntryPoint, ObjectHeader, ObjectLayout,
    PackageObject, ThinPtr, Value,
};
use bex2_scheduler::{BexTask, Scheduler, TelemetryHooks};

use crate::{
    decode::{Inputs, Reply, decode_reply},
    encode::Encoder,
    engine::{Cx, ReplyWaker, reply_waker, wait_for_reply},
    handles::{HandleTable, Pinned},
    hostvalue::{self, HostValueHold},
    program::{FnTy, Program, RuntimeType},
    scan,
};

/// Status of a host reply: the function returned (bytes = one self-describing value).
pub const REPLY_RETURNED: u32 = 0;
/// Status of a host reply: the function threw (bytes = one self-describing value).
pub const REPLY_THREW: u32 = 1;
/// Status of a host reply: a host error (`baml.errors.HostCallable` record).
pub const REPLY_HOST_ERROR: u32 = 2;
/// Status of a host reply: the host function panicked.
pub const REPLY_PANIC: u32 = 3;

/// Why a host call ended its call (see [`HostSink::refuse_call`]).
#[derive(Clone, Debug, Default)]
pub struct Violation {
    /// What was wrong; names the host function.
    pub message: String,
    /// True: the host's reply broke the function type, the call ends
    /// Panicked with `baml.panics.HostContractViolation` (bytes from
    /// [`crate::encode::contract_violation`]). False: the library could not
    /// make the host call, the call ends Refused with `message`.
    pub violation: bool,
    /// The host exception's class and language, for a host error the throws
    /// type refused.
    pub class_name: Option<String>,
    pub language: Option<String>,
}

/// Where host calls go: implemented by the library.
pub trait HostSink: Send + Sync {
    /// Posts a host call of `call`'s code to host function `host_fn` with the
    /// encoded arguments; the answer arrives in `slot`. Returns the reply id
    /// (0: the library is gone, nobody will answer).
    fn post_host_call(&self, call: u64, host_fn: u64, args: Vec<u8>, slot: Arc<ReplySlot>) -> u64;

    /// Ends `call` with `why`, on the path a cancel takes: its tasks are
    /// cancelled where they wait, and it ends with `why` however its code
    /// goes on. False when the call is unknown or finished, or the library
    /// cannot (then the task's raised violation ends the call if uncaught).
    fn refuse_call(&self, _call: u64, _why: &Violation) -> bool {
        false
    }
}

/// One waiting host call: what the host answers, and what the library needs
/// to account for an answer nobody reads.
pub struct ReplySlot {
    state: Mutex<SlotState>,
    program: Arc<Program>,
    handles: Arc<HandleTable>,
    fn_ty: FnTy,
    call: u64,
    /// Holds on the drop notices of the host function and of the host values
    /// in the arguments: their dropped events wait while the host call can
    /// still be named.
    _holds: Vec<HostValueHold>,
}

#[derive(Default)]
struct SlotState {
    answer: Option<Answer>,
    /// The task stopped waiting (cancelled, deadline): an answer is dropped.
    abandoned: bool,
    waker: Option<ReplyWaker>,
}

struct Answer {
    status: u32,
    bytes: Vec<u8>,
    /// The handles the reply names, pinned until it is decoded or dropped.
    pinned: Pinned,
    found: scan::Found,
}

impl ReplySlot {
    /// Delivers the host's answer and wakes the waiting task (any thread).
    /// Returns false when it was already answered. The handles the bytes
    /// name are pinned until they are read; when the task no longer waits,
    /// the tokens and host function ids in them are reported dropped at once.
    pub fn answer(&self, status: u32, bytes: Vec<u8>) -> bool {
        let found = scan::reply(&self.program, &self.fn_ty, status, &bytes);
        let pinned = self.handles.pin(&found.handles);
        let mut st = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if st.answer.is_some() {
            return false;
        }
        if st.abandoned {
            drop(st);
            self.report(&found);
            return true;
        }
        st.answer = Some(Answer {
            status,
            bytes,
            pinned,
            found,
        });
        if let Some(w) = st.waker.as_ref() {
            w.wake();
        }
        true
    }

    fn report(&self, found: &scan::Found) {
        for &t in &found.host_values {
            hostvalue::report_unkept_value(self.call, t);
        }
        for &f in &found.host_fns {
            hostvalue::report_unkept_fn(self.call, f);
        }
    }

    fn ready(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .answer
            .is_some()
    }

    fn take(&self) -> Option<Answer> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .answer
            .take()
    }

    /// The task stopped waiting: an answer already here, or arriving later,
    /// is dropped and its ids reported.
    fn abandon(&self) {
        let mut st = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        st.abandoned = true;
        st.waker = None;
        if let Some(a) = st.answer.take() {
            drop(st);
            self.report(&a.found);
        }
    }
}

/// What the closure body needs, installed by the library at init.
pub struct HostRegistry {
    pub program: Arc<Program>,
    pub handles: Arc<HandleTable>,
    pub sink: Arc<dyn HostSink>,
    sigs: Mutex<Vec<FnTy>>,
}

static REGISTRY: RwLock<Option<Arc<HostRegistry>>> = RwLock::new(None);

impl HostRegistry {
    pub fn install(program: Arc<Program>, handles: Arc<HandleTable>, sink: Arc<dyn HostSink>) {
        *REGISTRY
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::new(Self {
            program,
            handles,
            sink,
            sigs: Mutex::new(Vec::new()),
        }));
    }

    pub fn uninstall() {
        *REGISTRY
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    }

    fn current() -> Option<Arc<Self>> {
        REGISTRY
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

/// Makes the closure for host function `host_fn` declared as `fn_ty`,
/// passed in the bytes of call `call` (the decoder calls this). The caller
/// stores the result into a root before its next allocation.
pub fn new_host_closure(
    cx: &mut Cx,
    call: u64,
    host_fn: u64,
    fn_ty: &FnTy,
) -> Result<Value, String> {
    let reg = HostRegistry::current().ok_or("library not initialized")?;
    let sig = {
        let mut sigs = reg
            .sigs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let i = sigs.iter().position(|s| s == fn_ty).unwrap_or_else(|| {
            sigs.push(fn_ty.clone());
            sigs.len() - 1
        });
        i as i64
    };
    // The notice is rooted by `alloc_closure_from_values`, which roots its
    // captures across its own allocation; nothing allocates in between.
    let notice = hostvalue::new_host_fn_notice(cx, call, host_fn);
    let caps = [
        // Slot 0 as `alloc_rust_task_closure` lays it out (its target);
        // unused: the entry calls the body directly.
        Value::int(0),
        Value::int(host_fn as i64),
        Value::int(sig),
        Value::int(call as i64),
        notice,
    ];
    // SAFETY: a static entry with the closure trampoline convention.
    let entry = unsafe {
        EntryPoint::from_ptr(
            std::ptr::NonNull::new(host_closure_trampoline as *const () as *mut u8)
                .ok_or("null entry")?,
        )
    };
    // SAFETY: a running worker; the captures are live values.
    Ok(unsafe {
        cx.worker()
            .alloc_closure_from_values(entry, None, CalleeLayout::EMPTY, &[], &caps)
    })
}

/// The entry of a host function's closure, called by compiled code like any
/// closure (`x0` worker, `x1` args, `x2` argc, `x3` out, `x4`/`x5` type
/// arguments). It is `bex2_rust_closure_trampoline` plus what compiled
/// closure entries do (`baml_cranelift` `push_anchor_segment`): when the
/// enclosing anchor segment records no runtime call (`anchor_fp == 0`), it
/// records the compiled caller's frame there (its `sp`, return address and
/// `fp`), so a collection while this task waits for the host still walks
/// the caller's frames and updates the values in them; it clears them again
/// on return. Then it pushes a sentinel segment so walks stop before the
/// Rust frames below, calls [`host_fn_entry`], and sets `x21` to the live
/// worker it returns (the task may have moved).
#[cfg(target_arch = "aarch64")]
#[unsafe(naked)]
unsafe extern "C" fn host_closure_trampoline(
    _worker: *mut OSWorker,
    _args: *const Value,
    _argc: usize,
    _out: *mut Value,
    _type_args: *const Value,
    _ntypeargs: usize,
) {
    use bex2_abi::OS_WORKER_ANCHOR_HEAD_OFFSET;
    use bex2_heap::{ANCHOR_SEGMENT_FP_OFFSET, ANCHOR_SEGMENT_PC_OFFSET, ANCHOR_SEGMENT_SP_OFFSET};
    core::arch::naked_asm!(
        "sub sp, sp, #80",
        "stp x29, x30, [sp, #0]",
        "mov x29, sp",
        "str x19, [sp, #64]",
        "mov x19, xzr",
        // The enclosing segment: record the compiled caller's frame unless a
        // runtime call is recorded there already.
        "ldr x9, [x0, #{HEAD}]",
        "cbz x9, 2f",
        "ldr x10, [x9, #{AFP}]",
        "cbnz x10, 2f",
        "add x10, x29, #80",
        "str x10, [x9, #{ASP}]",
        "ldr x10, [x29, #8]",
        "str x10, [x9, #{APC}]",
        "ldr x10, [x29, #0]",
        "str x10, [x9, #{AFP}]",
        "mov x19, x9",
        "2:",
        // A sentinel segment (stop_fp = our frame, no anchor).
        "ldr x9, [x0, #{HEAD}]",
        "str x9, [sp, #16]",
        "str x29, [sp, #24]",
        "stp xzr, xzr, [sp, #32]",
        "str xzr, [sp, #48]",
        "add x9, sp, #16",
        "str x9, [x0, #{HEAD}]",
        "bl {body}",
        // The body returns the live worker.
        "mov x21, x0",
        "ldr x9, [sp, #16]",
        "str x9, [x21, #{HEAD}]",
        "cbz x19, 3f",
        "str xzr, [x19, #{ASP}]",
        "str xzr, [x19, #{APC}]",
        "str xzr, [x19, #{AFP}]",
        "3:",
        "ldr x19, [sp, #64]",
        "ldp x29, x30, [sp, #0]",
        "add sp, sp, #80",
        "ret",
        HEAD = const OS_WORKER_ANCHOR_HEAD_OFFSET,
        ASP = const ANCHOR_SEGMENT_SP_OFFSET,
        APC = const ANCHOR_SEGMENT_PC_OFFSET,
        AFP = const ANCHOR_SEGMENT_FP_OFFSET,
        body = sym host_fn_entry,
    );
}

/// The x86-64 System V form of the entry above (`rdi` worker, `rsi` args,
/// `rdx` argc, `rcx` out, `r8`/`r9` type arguments), with the same frame
/// layout as `bex2_rust_closure_trampoline`'s x86-64 shim: it records the
/// compiled caller's frame in the enclosing segment when that records no
/// runtime call (`sp` = our `rbp + 16`, the return address, the caller's
/// `rbp`), pushes a sentinel segment with `stop_fp` = our `rbp`, calls
/// [`host_fn_entry`] and sets `r15` to the live worker it returns.
#[cfg(all(target_arch = "x86_64", not(windows)))]
#[unsafe(naked)]
unsafe extern "C" fn host_closure_trampoline(
    _worker: *mut OSWorker,
    _args: *const Value,
    _argc: usize,
    _out: *mut Value,
    _type_args: *const Value,
    _ntypeargs: usize,
) {
    use bex2_abi::OS_WORKER_ANCHOR_HEAD_OFFSET;
    use bex2_heap::{ANCHOR_SEGMENT_FP_OFFSET, ANCHOR_SEGMENT_PC_OFFSET, ANCHOR_SEGMENT_SP_OFFSET};
    core::arch::naked_asm!(
        "push rbp",
        "mov rbp, rsp",
        // rbx remembers the enclosing segment we wrote to (0: none).
        "push rbx",
        // The 40-byte sentinel segment; the stack stays 16-byte aligned.
        "sub rsp, 40",
        "xor ebx, ebx",
        "mov r10, [rdi + {HEAD}]",
        "test r10, r10",
        "jz 2f",
        "mov r11, [r10 + {AFP}]",
        "test r11, r11",
        "jnz 2f",
        "lea r11, [rbp + 16]",
        "mov [r10 + {ASP}], r11",
        "mov r11, [rbp + 8]",
        "mov [r10 + {APC}], r11",
        "mov r11, [rbp]",
        "mov [r10 + {AFP}], r11",
        "mov rbx, r10",
        "2:",
        "mov r10, [rdi + {HEAD}]",
        "mov [rsp + 0], r10",
        "mov [rsp + 8], rbp",
        "mov qword ptr [rsp + 16], 0",
        "mov qword ptr [rsp + 24], 0",
        "mov qword ptr [rsp + 32], 0",
        "mov [rdi + {HEAD}], rsp",
        "call {body}",
        // The body returns the live worker.
        "mov r15, rax",
        "mov r10, [rsp + 0]",
        "mov [r15 + {HEAD}], r10",
        "test rbx, rbx",
        "jz 3f",
        "mov qword ptr [rbx + {ASP}], 0",
        "mov qword ptr [rbx + {APC}], 0",
        "mov qword ptr [rbx + {AFP}], 0",
        "3:",
        "add rsp, 40",
        "pop rbx",
        "pop rbp",
        "ret",
        HEAD = const OS_WORKER_ANCHOR_HEAD_OFFSET,
        ASP = const ANCHOR_SEGMENT_SP_OFFSET,
        APC = const ANCHOR_SEGMENT_PC_OFFSET,
        AFP = const ANCHOR_SEGMENT_FP_OFFSET,
        body = sym host_fn_entry,
    );
}

/// Without task switching a host function cannot wait (the decoder refuses
/// host functions on such targets); this only keeps the entry defined.
#[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
unsafe extern "C" fn host_closure_trampoline(
    worker: *mut OSWorker,
    args: *const Value,
    argc: usize,
    out: *mut Value,
    _type_args: *const Value,
    _ntypeargs: usize,
) {
    // SAFETY: forwarded closure-call arguments.
    let _ = unsafe { host_fn_entry(worker, args, argc, out) };
}

/// Capture `i` (after the trampoline address) of a Rust task closure.
fn capture(closure: Value, i: usize) -> Option<Value> {
    // SAFETY: layout checked first; a closure's captures are cells written
    // when it was made, read on the running worker.
    unsafe {
        if value_layout(closure) != Some(ObjectLayout::Closure) {
            return None;
        }
        let obj = closure.as_ptr()?;
        let clo = obj.cast::<ClosureObject>().as_ref();
        let caps = clo.captures();
        let cell = caps.get(i + 1)?.cell;
        Some(cell.as_ref().value.get_relaxed())
    }
}

/// The call each task runs code for, by task slot address (see the module doc).
static TAGS: Mutex<Option<HashMap<usize, u64>>> = Mutex::new(None);
/// The scheduler the spawn hook is installed on (its address).
static HOOKED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn tags() -> std::sync::MutexGuard<'static, Option<HashMap<usize, u64>>> {
    TAGS.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The spawn hook: a child runs code for its parent's call.
fn on_task_spawn(parent: *mut BexTask, child: *mut BexTask) {
    let mut t = tags();
    let map = t.get_or_insert_with(HashMap::new);
    match map.get(&(parent as usize)).copied() {
        Some(call) => {
            map.insert(child as usize, call);
        }
        None => {
            map.remove(&(child as usize));
        }
    }
}

/// Tags the task running on `cx` (a call's own task, when the decoder reads
/// its arguments) as running code for `call`, and makes sure the spawn hook
/// that passes the tag on to its children is installed.
pub fn tag_running_call(cx: &mut Cx, call: u64) {
    let task = current_task(cx);
    if task.is_null() {
        return;
    }
    let w = cx.worker();
    let sched: Option<*const Scheduler> = Scheduler::from_worker(w).map(std::ptr::from_ref);
    if let Some(s) = sched
        && HOOKED.swap(s as usize, std::sync::atomic::Ordering::AcqRel) != s as usize
    {
        // Installing waits for a running collection to end: in the native
        // state, so that collection does not wait for this worker.
        let _native = w.native_guard();
        // SAFETY: the scheduler outlives its workers.
        unsafe { &*s }.set_telemetry_hooks(TelemetryHooks {
            on_task_spawn: Some(on_task_spawn),
            ..TelemetryHooks::default()
        });
    }
    tags()
        .get_or_insert_with(HashMap::new)
        .insert(task as usize, call);
}

/// The call the task on `cx` runs code for, if tagged.
fn running_call(cx: &mut Cx) -> Option<u64> {
    let task = current_task(cx);
    if task.is_null() {
        return None;
    }
    tags().as_ref()?.get(&(task as usize)).copied()
}

/// Raises the scheduler's cancellation exception in the task on `cx`.
fn raise_cancelled(cx: &mut Cx) -> *mut OSWorker {
    let w = cx.worker();
    let sched: Option<*const Scheduler> = Scheduler::from_worker(w).map(std::ptr::from_ref);
    let exc = match sched {
        // SAFETY: the scheduler outlives its workers.
        Some(s) => unsafe { &*s }.alloc_cancelled_exception(w),
        None => w.alloc_string_val("Cancelled").with_panic(),
    };
    w.set_exception(exc);
    cx.worker
}

/// The task this code runs in, if any.
fn current_task(cx: &mut Cx) -> *mut BexTask {
    cx.worker().ext.current_task.cast::<BexTask>()
}

/// Ends the running call with `why` (through the library) and raises a
/// `baml.panics.HostContractViolation` panic in this task (a string panic
/// when the program has no such class), so compiled code never reads the
/// reply. Returns the live worker.
#[allow(clippy::needless_pass_by_value)]
fn violation(reg: &HostRegistry, cx: &mut Cx, call: u64, why: Violation) -> *mut OSWorker {
    let _ = reg.sink.refuse_call(call, &why);
    let anchor = cx.worker().runtime().cancelled_class();
    let exc = match find_class(&reg.program, anchor, "panics", "HostContractViolation") {
        Some(class) => {
            let ctx = cx.ctx();
            let w = cx.worker();
            let mark = w.root_mark();
            let msg = w.alloc_string_val(&why.message);
            let r_msg = w.push_root(msg);
            let opt = |w: &mut OSWorker, s: &Option<String>| match s {
                Some(s) => w.alloc_string_val(s),
                None => Value::NULL,
            };
            let cn = opt(w, &why.class_name);
            let r_cn = w.push_root(cn);
            let lang = opt(w, &why.language);
            let r_lang = w.push_root(lang);
            let fields = [w.get_root(r_msg), w.get_root(r_cn), w.get_root(r_lang)];
            let v = baml_native_rt::__glue::alloc_instance_by_class(
                ctx,
                class.addr().as_ptr().cast::<u8>(),
                &fields,
            );
            cx.worker().pop_roots_to(mark);
            v
        }
        None => cx
            .worker()
            .alloc_string_val(&format!("HostContractViolation: {}", why.message)),
    };
    cx.worker().set_exception(exc.with_panic());
    cx.worker
}

/// A class of the `baml` package (`baml.<ns>.<name>`), found through the
/// packages of the program's listed types.
fn find_class(
    program: &Program,
    anchor: Option<ThinPtr<ClassObject>>,
    ns: &str,
    name: &str,
) -> Option<ThinPtr<ClassObject>> {
    let qualified = format!("baml.{ns}.{name}");
    for t in &program.types {
        if t.qualified_name == qualified
            && let RuntimeType::Class(c) = t.runtime
        {
            return Some(c);
        }
    }
    let search = |pkg: ThinPtr<PackageObject>| -> Option<ThinPtr<ClassObject>> {
        // SAFETY: package objects live in static arenas for the program's life.
        let p = unsafe { pkg.as_ref() };
        // SAFETY: as above.
        unsafe { p.classes.as_slice_unchecked() }
            .iter()
            .find(|(l, _)| &*l.name == name && &*l.namespace == ns)
            .map(|(_, c)| *c)
    };
    // The runtime's registered `baml.panics.Cancelled` lives in the `baml`
    // package itself.
    // SAFETY: a static class object.
    if let Some(pkg) = anchor.and_then(|c| *unsafe { c.as_ref() }.package())
        && let Some(c) = search(pkg)
    {
        return Some(c);
    }
    for t in &program.types {
        // SAFETY: class and enum objects are static; their package too.
        let pkg = match t.runtime {
            RuntimeType::Class(c) => *unsafe { c.as_ref() }.package(),
            RuntimeType::Enum(e) => *unsafe { e.as_ref() }.package(),
            RuntimeType::Interface(_) | RuntimeType::None => None,
        };
        let Some(pkg) = pkg else { continue };
        if let Some(c) = search(pkg) {
            return Some(c);
        }
        // SAFETY: as above.
        let pref = unsafe { pkg.as_ref() };
        // SAFETY: as above.
        for edge in unsafe { pref.dependencies.as_slice_unchecked() } {
            // SAFETY: an edge target starts with an object header.
            let layout = unsafe { (*edge.target.addr().as_ptr().cast::<ObjectHeader>()).layout };
            if layout == ObjectLayout::Package {
                // SAFETY: checked above.
                if let Some(c) = search(unsafe { edge.target.cast::<PackageObject>() }) {
                    return Some(c);
                }
            }
        }
    }
    None
}

/// The closure body (a `RustTaskTrampolineFn`): `args[0]` is the closure,
/// `args[1..argc]` the arguments. Returns the live worker.
unsafe extern "C" fn host_fn_entry(
    worker: *mut OSWorker,
    args: *const Value,
    argc: usize,
    out: *mut Value,
) -> *mut OSWorker {
    let mut cx = Cx { worker };
    let task = current_task(&mut cx);
    // SAFETY: the closure call convention passes `argc` values.
    let all: Vec<Value> = unsafe { std::slice::from_raw_parts(args, argc) }.to_vec();
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        call_host(&mut cx, &all, out)
    }));
    match r {
        Ok(w) => w,
        // A panic of our own, possibly after the task moved: the worker that
        // runs it now is the one the scheduler records.
        Err(_) => {
            let live = if task.is_null() {
                worker
            } else {
                // SAFETY: the task runs this code, so its slot is live.
                let w = unsafe { (*task).current_worker.cast::<OSWorker>() };
                if w.is_null() { worker } else { w }
            };
            let mut cx = Cx { worker: live };
            match HostRegistry::current() {
                Some(reg) => {
                    let call = all
                        .first()
                        .and_then(|c| capture(*c, 2))
                        .and_then(Value::as_int)
                        .unwrap_or(0) as u64;
                    violation(
                        &reg,
                        &mut cx,
                        call,
                        Violation {
                            message: "the library failed while calling a host function".to_string(),
                            ..Violation::default()
                        },
                    )
                }
                None => raise_cancelled(&mut cx),
            }
        }
    }
}

fn call_host(cx: &mut Cx, all: &[Value], out: *mut Value) -> *mut OSWorker {
    let Some(reg) = HostRegistry::current() else {
        // Shutting down: nobody hears about this call any more.
        return raise_cancelled(cx);
    };
    let Some(&closure) = all.first() else {
        return raise_cancelled(cx);
    };
    let int = |i: usize| capture(closure, i).and_then(Value::as_int);
    let (Some(host_fn), Some(sig), Some(call)) = (int(0), int(1), int(2)) else {
        return raise_cancelled(cx);
    };
    let host_fn = host_fn as u64;
    let call = running_call(cx).unwrap_or(call as u64);
    let Some(fn_ty) = reg
        .sigs
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(sig as usize)
        .cloned()
    else {
        return raise_cancelled(cx);
    };
    let refuse = |cx: &mut Cx, why: String| {
        violation(
            &reg,
            cx,
            call,
            Violation {
                message: format!("host function {host_fn}: {why}"),
                ..Violation::default()
            },
        )
    };
    // A cancelled task never reaches the host again (under
    // `catch_all_panics` in a loop it would otherwise post host calls
    // without end): it gets the cancellation here, as at its next wait.
    let task = current_task(cx);
    if task.is_null() {
        return refuse(
            cx,
            "a host function needs a task (task switching)".to_string(),
        );
    }
    // SAFETY: the running task's slot.
    if unsafe { (*task).is_cancelled() } {
        return raise_cancelled(cx);
    }
    // 1. The arguments, self-describing; holds on the function's drop
    //    notice and the host values written.
    let enc = Encoder {
        program: &reg.program,
        handles: &reg.handles,
    };
    let mut bytes = Vec::new();
    let mut holds = match enc.host_args_held(&fn_ty.params, &all[1..], &mut bytes) {
        Ok(h) => h,
        Err(e) => return refuse(cx, format!("cannot pass its arguments: {e}")),
    };
    if let Some(h) = capture(closure, 3).and_then(hostvalue::payload_hold) {
        holds.push(h);
    }
    let slot = Arc::new(ReplySlot {
        state: Mutex::new(SlotState::default()),
        program: Arc::clone(&reg.program),
        handles: Arc::clone(&reg.handles),
        fn_ty: fn_ty.clone(),
        call,
        _holds: holds,
    });
    let Some(waker) = reply_waker(cx) else {
        return refuse(cx, "a host function needs task switching".to_string());
    };
    slot.state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .waker = Some(waker);
    // 2. Post and wait.
    if reg
        .sink
        .post_host_call(call, host_fn, bytes, Arc::clone(&slot))
        == 0
    {
        return raise_cancelled(cx);
    }
    let ready = || slot.ready();
    if wait_for_reply(cx, &ready).is_err() {
        // Cancelled (or the deadline passed): the exception propagates; an
        // answer that arrives later is dropped and its ids reported.
        slot.abandon();
        return cx.worker;
    }
    let Some(answer) = slot.take() else {
        return refuse(cx, "the host's reply vanished".to_string());
    };
    // 3. Decode on the live worker; the reply's handles stay pinned until
    //    the value is stored.
    let inputs = Inputs {
        program: &reg.program,
        handles: &reg.handles,
        call,
        at: answer.pinned.at,
    };
    if answer.status == REPLY_THREW && fn_ty.throws == crate::program::Ty::Never {
        // Accepted bytes never decoded: their ids are reported.
        slot.report(&answer.found);
        return violation(
            &reg,
            cx,
            call,
            Violation {
                message: format!(
                    "host function {host_fn}: the host threw, and the function type declares \
                     no throws"
                ),
                violation: true,
                ..Violation::default()
            },
        );
    }
    let r = decode_reply(&inputs, cx, &fn_ty, answer.status, &answer.bytes).map_err(|e| {
        // What was refused, in the words hosts already match on.
        match answer.status {
            REPLY_RETURNED => format!("the host's result does not fit the declared type: {e}"),
            REPLY_THREW => {
                format!("the host's thrown value does not fit the declared type: {e}")
            }
            REPLY_PANIC => format!("the host's panic: {e}"),
            REPLY_HOST_ERROR => e,
            other => format!("the host replied with unknown status {other}"),
        }
    });
    match r {
        // SAFETY: `out` is the closure call's result slot; nothing allocated
        // since `v` was built.
        Ok(Reply::Returned(v)) => unsafe { *out = v },
        Ok(Reply::Threw(v)) => cx.worker().set_exception(v),
        Err(e) => {
            let (class_name, language) = host_error_fields(&e);
            return violation(
                &reg,
                cx,
                call,
                Violation {
                    message: format!("host function {host_fn}: {e}"),
                    violation: true,
                    class_name,
                    language,
                },
            );
        }
    }
    drop(answer);
    cx.worker
}

/// The host exception's class and language from a refused host error's
/// message (`decode` writes `the host raised an error (<class>, <language>)`).
fn host_error_fields(msg: &str) -> (Option<String>, Option<String>) {
    let Some(rest) = msg.split("the host raised an error (").nth(1) else {
        return (None, None);
    };
    let Some(inner) = rest.split(')').next() else {
        return (None, None);
    };
    let mut parts = inner.splitn(2, ", ");
    let class = parts.next().filter(|s| !s.is_empty()).map(str::to_string);
    let lang = parts.next().filter(|s| !s.is_empty()).map(str::to_string);
    (class, lang)
}

#[cfg(test)]
mod tests {
    use super::host_error_fields;

    #[test]
    fn host_error_fields_come_from_the_message() {
        let (c, l) = host_error_fields(
            "the host raised an error (ValueError, python), and the function type's throws",
        );
        assert_eq!(c.as_deref(), Some("ValueError"));
        assert_eq!(l.as_deref(), Some("python"));
        assert_eq!(host_error_fields("other"), (None, None));
    }
}
