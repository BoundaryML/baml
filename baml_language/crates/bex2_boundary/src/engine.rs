//! What the library needs from the runtime, built cleanly over [`bex2_embed`]
//! with **zero Rust frames** on `BexTaskStack`:
//!
//! - **Async calls** enter through [`bex2_embed::call::Engine::spawn_root_call`]:
//!   decode runs in [`bex2_embed::call::RootCall::prepare`] and encode runs in
//!   [`bex2_embed::call::RootCall::complete`], both on the worker's 8 MiB OS
//!   scheduler stack (`OSWorker.scheduler_sp`), never on a task stack.
//! - **Worker slot 0** is driven by one library thread running
//!   [`bex2_embed::call::Engine::serve`] (no pump task).
//! - **Sync calls** of functions that cannot wait run inline on the calling
//!   host thread through a pooled [`bex2_embed::inline::Guest`] mutator on a
//!   guest stack (`call_trampoline` catches any unexpected park as a panic
//!   rather than aborting the process).
//! - **Cancel and deadlines** use generation-checked [`bex2_embed::task::CallHandle`]
//!   and [`bex2_embed::task::CancelToken`].

use std::{
    ffi::c_void,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicU32, AtomicUsize, Ordering},
    },
    thread::JoinHandle,
};

use bex2_embed::{
    call::{
        BootSlots, Engine as EmbedEngine, ProgramInitFn, ProgramTables as EmbedProgramTables,
        RootCall, RootCallEnd, TaskFailedHook, TrampolineFn, UnwindTable,
    },
    heap::{OSWorker, Value, Worker},
    inline::Guest,
    roots::{RootVisitorFn, RootsRegistration},
    sysops::HostSysops,
    task::{CallHandle, CancelToken},
    version::{CONTRACT_VERSION, runtime_contract_version},
};

use crate::deadline::DeadlineKey;

/// Whether the runtime switches tasks on this target: aarch64 and x86-64 System V.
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

/// Live worker context passed into decode/finish/hostfn callbacks.
pub struct Cx {
    pub worker: *mut OSWorker,
}

impl Cx {
    pub fn worker(&mut self) -> &mut OSWorker {
        // SAFETY: a `Cx` is only made for the live worker running this code.
        unsafe { &mut *self.worker }
    }

    pub fn embed_worker(&mut self) -> Worker<'_> {
        Worker::new(self.worker())
    }
}

/// How a call ended, as the engine saw it.
pub enum Outcome {
    /// The function returned this value (valid until the next allocation).
    Returned(Value),
    /// The function threw (or raised a panic, `Value::is_panic`). `context`
    /// is the live `baml.errors.Context` (or `Value::NULL`). `cancelled`
    /// is true when it is the scheduler's cancellation exception.
    Threw {
        value: Value,
        context: Value,
        cancelled: bool,
    },
    /// The arguments were refused, or the library failed before the function
    /// ran; the function never ran.
    Refused(String),
    /// Cancelled before the function started.
    CancelledBeforeStart,
}

/// One call, as the library hands it to the engine.
pub trait CallBody: Send + 'static {
    /// The call id (stored as the task's embedder word so spawned children know
    /// which call owns their host callbacks).
    fn call_id(&self) -> u64;

    /// The function to run.
    fn trampoline(&self) -> TrampolineFn;

    /// Decodes arguments into `args` and optional generic type arguments into
    /// `type_args` (both GC-rooted task/guest slots).
    fn decode(
        &mut self,
        cx: &mut Cx,
        args: &mut Vec<Value>,
        type_args: &mut Vec<Value>,
    ) -> Result<(), String>;

    /// Reports the end of the call. Runs on the worker the call ended on; must not park.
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
/// The library refused a host function's reply (`hostfn`).
pub const CAUSE_REFUSED: u32 = 3;

/// Why a call was refused (`CAUSE_REFUSED`).
#[derive(Clone, Default, Debug)]
pub struct Refusal {
    pub message: String,
    pub violation: bool,
    pub class_name: Option<String>,
    pub language: Option<String>,
}

/// Cancel state of one call, shared by the host side, the deadline timer, and the call task.
#[derive(Default)]
pub struct CallCtl {
    inner: Mutex<CtlState>,
    /// The first cause that fired (`CAUSE_*`).
    pub cause: AtomicU32,
    refusal: Mutex<Refusal>,
    /// The call's entry in the deadline timer, while armed.
    pub(crate) armed: Mutex<Option<DeadlineKey>>,
}

#[derive(Default)]
struct CtlState {
    handle: Option<CallHandle>,
    requested: bool,
    finished: bool,
    /// Cancel tokens the host passed with the call. Stored inside `CtlState`
    /// so `link_tokens` (from worker `prepare`) and `attach_handle` (from host
    /// `submit`) cannot race and drop token attachment.
    linked: Vec<CancelToken>,
}

/// Whether `subject` implements `iface` (`reflect.Type._implements`).
pub(crate) unsafe fn type_implements(
    worker: *mut OSWorker,
    subject: baml_type::RealizedTy<bex2_heap_types::TypeHead>,
    iface: baml_type::RealizedTy<bex2_heap_types::TypeHead>,
) -> bool {
    let mut w = Worker::new(unsafe { &mut *worker });
    w.type_implements(subject, iface)
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl CallCtl {
    fn state(&self) -> std::sync::MutexGuard<'_, CtlState> {
        lock(&self.inner)
    }

    /// Requests cancellation with `cause` (first cause wins). Returns false if already finished.
    pub fn cancel(&self, engine: &Engine, cause: u32) -> bool {
        let handle = {
            let mut st = self.state();
            if st.finished {
                return false;
            }
            st.requested = true;
            let _ =
                self.cause
                    .compare_exchange(CAUSE_NONE, cause, Ordering::AcqRel, Ordering::Acquire);
            st.handle
        };
        if let Some(h) = handle {
            let _ = h.cancel(&engine.embed);
        }
        true
    }

    /// Ends the call as refused with `why`, unless another cause came first.
    pub fn refuse(&self, engine: &Engine, why: Refusal) -> bool {
        {
            let mut cur = lock(&self.refusal);
            if self.cause() == CAUSE_NONE && cur.message.is_empty() {
                *cur = why;
            }
        }
        self.cancel(engine, CAUSE_REFUSED)
    }

    pub fn refusal(&self) -> Refusal {
        lock(&self.refusal).clone()
    }

    pub fn cause(&self) -> u32 {
        self.cause.load(Ordering::Acquire)
    }

    pub fn effective_cause(&self) -> u32 {
        match self.cause() {
            CAUSE_NONE if self.state().linked.iter().any(CancelToken::is_cancelled) => {
                CAUSE_CANCELLED
            }
            c => c,
        }
    }

    /// Attaches host-passed `baml.spawn.CancelToken`s to this call's task handle.
    pub fn link_tokens(&self, engine: &Engine, tokens: Vec<CancelToken>) -> bool {
        if tokens.iter().any(CancelToken::is_cancelled) {
            self.cancel(engine, CAUSE_CANCELLED);
            return false;
        }
        let (handle, to_attach) = {
            let mut st = self.state();
            let h = st.handle;
            let attach = if h.is_some() {
                tokens.clone()
            } else {
                Vec::new()
            };
            st.linked = tokens;
            (h, attach)
        };
        if let Some(h) = handle {
            for tok in &to_attach {
                let _ = h.attach_token(&engine.embed, tok);
            }
            if to_attach.iter().any(CancelToken::is_cancelled) {
                let _ = self.cause.compare_exchange(
                    CAUSE_NONE,
                    CAUSE_CANCELLED,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                );
                let _ = h.cancel(&engine.embed);
            }
        }
        true
    }

    /// Records `handle` for a spawned root call; attaches any tokens that
    /// `link_tokens` already recorded and cancels immediately if a cancel or
    /// token fired before the handle was stored.
    fn attach_handle(&self, engine: &Engine, handle: CallHandle) {
        let (already_requested, linked) = {
            let mut st = self.state();
            if st.finished {
                return;
            }
            st.handle = Some(handle);
            (st.requested, st.linked.clone())
        };
        for tok in &linked {
            let _ = handle.attach_token(&engine.embed, tok);
        }
        if already_requested || linked.iter().any(CancelToken::is_cancelled) {
            if !already_requested {
                let _ = self.cause.compare_exchange(
                    CAUSE_NONE,
                    CAUSE_CANCELLED,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                );
            }
            let _ = handle.cancel(&engine.embed);
        }
    }

    /// Returns false if a cancel arrived before execution started.
    fn check_not_cancelled_before_start(&self) -> bool {
        !self.state().requested
    }

    fn finish(&self) {
        let mut st = self.state();
        st.finished = true;
        st.handle = None;
    }
}

const GUEST_STACK: usize = 4 * 1024 * 1024;
/// Most guest workers the engine keeps registered.
pub const MAX_GUESTS: usize = 16;
/// Stack size for the dedicated worker-0 serving thread.
const MAIN_STACK: usize = 16 * 1024 * 1024;

struct GuestPool {
    idle: Vec<Guest>,
    live: usize,
}

/// The running boundary engine backed by [`bex2_embed::call::Engine`].
pub struct Engine {
    embed: Arc<EmbedEngine>,
    driver: Mutex<Option<JoinHandle<()>>>,
    guests: Mutex<GuestPool>,
    guests_cv: Condvar,
    guest_count: AtomicUsize,
}

unsafe impl Send for Engine {}
unsafe impl Sync for Engine {}

impl Engine {
    /// Creates the runtime via `bex2_embed`, runs static program init, and
    /// starts the worker-0 serving thread.
    pub fn start(
        tables: ProgramTables,
        workers: usize,
        sysops: HostSysops,
    ) -> Result<Arc<Self>, String> {
        let rt_ver = runtime_contract_version();
        if rt_ver.0 != CONTRACT_VERSION.0 {
            return Err(format!(
                "bex2_embed contract version mismatch: runtime {rt_ver:?}, expected {}.x",
                CONTRACT_VERSION.0
            ));
        }

        let embed_tables = EmbedProgramTables {
            stack_maps: tables.stack_maps,
            unwind_table: tables.unwind_table,
            init: Some(tables.init),
            global_count: tables.global_count,
            sysops,
        };
        // Run init on a 16 MiB stack thread to handle deep static initializers.
        let init_res = std::thread::Builder::new()
            .name("baml-lib-init".to_string())
            .stack_size(MAIN_STACK)
            // SAFETY: `tables` come from the compiled program's static rodata tables.
            .spawn(move || unsafe { EmbedEngine::start(embed_tables, workers) })
            .map_err(|e| format!("cannot start init thread: {e}"))?
            .join()
            .map_err(|_| "program initialization panicked".to_string())?;
        let embed = init_res.map_err(|msg| format!("program initialization failed: {msg}"))?;

        let driver = if Self::can_wait() {
            let serve_embed = Arc::clone(&embed);
            let h = std::thread::Builder::new()
                .name("baml-lib-worker-0".to_string())
                .stack_size(MAIN_STACK)
                .spawn(move || serve_embed.serve())
                .map_err(|e| format!("cannot start the library worker thread: {e}"))?;
            Some(h)
        } else {
            None
        };

        Ok(Arc::new(Self {
            embed,
            driver: Mutex::new(driver),
            guests: Mutex::new(GuestPool {
                idle: Vec::new(),
                live: 0,
            }),
            guests_cv: Condvar::new(),
            guest_count: AtomicUsize::new(0),
        }))
    }

    /// Guest workers registered now (`baml_lib_stats` "guests").
    pub fn guests(&self) -> usize {
        self.guest_count.load(Ordering::Relaxed)
    }

    /// Whether calls can wait (park) on this target.
    pub const fn can_wait() -> bool {
        TASK_SWITCHING
    }

    /// Registers an extra STW GC root visitor on the underlying runtime.
    ///
    /// # Safety
    /// See [`bex2_embed::call::Engine::register_roots`].
    pub unsafe fn register_roots(
        &self,
        visit: RootVisitorFn,
        ctx: *const c_void,
    ) -> RootsRegistration {
        unsafe { self.embed.register_roots(visit, ctx) }
    }

    /// Sets (or clears) the failed-task hook on the underlying scheduler.
    ///
    /// # Safety
    /// See [`bex2_embed::call::Engine::set_task_failed_hook`].
    pub unsafe fn set_task_failed_hook(&self, hook: Option<(TaskFailedHook, *const c_void)>) {
        unsafe { self.embed.set_task_failed_hook(hook) };
    }

    /// Starts a concurrent call on the runtime's workers with zero Rust frames
    /// on `BexTaskStack`.
    pub fn submit(&self, body: Box<dyn CallBody>) {
        if !Self::can_wait() {
            let _ = self.run_inline(body);
            return;
        }
        let call_id = body.call_id();
        let ctl = Arc::clone(body.ctl());
        let root_call = Box::new(BoundaryRootCall {
            body: Some(body),
            refused: None,
            cancelled_before_start: false,
        });
        let handle = self.embed.spawn_root_call(root_call, call_id);
        ctl.attach_handle(self, handle);
    }

    /// Runs a non-waiting call inline on the calling host thread via a pooled
    /// [`Guest`] mutator. Gives `body` back if all [`MAX_GUESTS`] are busy.
    pub fn run_inline(&self, body: Box<dyn CallBody>) -> Result<(), Box<dyn CallBody>> {
        let mut body = Some(body);
        let _ = self.on_guest(|worker| {
            if let Some(b) = body.take() {
                run_inline_call(worker, b);
            }
        });
        body.map_or(Ok(()), Err)
    }

    /// Runs `f` on a pooled [`Guest`] mutator on the guest's guard-paged stack.
    /// Returns `None` immediately if all [`MAX_GUESTS`] are busy.
    pub fn on_guest<R>(&self, f: impl FnOnce(*mut OSWorker) -> R) -> Option<R> {
        let mut guest = {
            let mut pool = lock(&self.guests);
            if let Some(g) = pool.idle.pop() {
                g
            } else if pool.live >= MAX_GUESTS && Self::can_wait() {
                return None;
            } else {
                pool.live += 1;
                self.guest_count.store(pool.live, Ordering::Relaxed);
                drop(pool);
                self.embed.new_guest(GUEST_STACK)
            }
        };

        let result = guest.run(|w| f(w.raw_mut()));
        let ok = result.is_some();

        self.return_guest(guest, ok);
        result
    }

    /// Runs `f` on a pooled [`Guest`] mutator, blocking on `guests_cv` until a
    /// guest slot becomes available when all [`MAX_GUESTS`] are busy.
    ///
    /// Both `idle` and `live` are updated under the same `guests` mutex before
    /// notifying `guests_cv`, preventing lost wakeups.
    pub fn on_guest_blocking<R>(&self, f: impl FnOnce(*mut OSWorker) -> R) -> Option<R> {
        let mut guest = {
            let mut pool = lock(&self.guests);
            loop {
                if let Some(g) = pool.idle.pop() {
                    break g;
                }
                if pool.live < MAX_GUESTS || !Self::can_wait() {
                    pool.live += 1;
                    self.guest_count.store(pool.live, Ordering::Relaxed);
                    drop(pool);
                    break self.embed.new_guest(GUEST_STACK);
                }
                pool = self
                    .guests_cv
                    .wait(pool)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
            }
        };

        let result = guest.run(|w| f(w.raw_mut()));
        let ok = result.is_some();

        self.return_guest(guest, ok);
        result
    }

    fn return_guest(&self, guest: Guest, ok: bool) {
        let dropped = {
            let mut pool = lock(&self.guests);
            let drop_guest = if ok && pool.idle.len() < MAX_GUESTS {
                pool.idle.push(guest);
                None
            } else {
                pool.live = pool.live.saturating_sub(1);
                self.guest_count.store(pool.live, Ordering::Relaxed);
                Some(guest)
            };
            self.guests_cv.notify_one();
            drop_guest
        };
        drop(dropped);
    }

    /// Stops worker slot 0 and all background workers cleanly.
    pub fn shutdown(&self) {
        self.embed.shutdown();
        if let Some(h) = lock(&self.driver).take() {
            let _ = h.join();
        }
        // SAFETY: Worker 0 and all background workers have exited above.
        unsafe { self.embed.drop_pending_calls() };
        let guests = {
            let mut pool = lock(&self.guests);
            let drained = std::mem::take(&mut pool.idle);
            pool.live = pool.live.saturating_sub(drained.len());
            self.guest_count.store(pool.live, Ordering::Relaxed);
            self.guests_cv.notify_all();
            drained
        };
        drop(guests);
    }
}

/// Zero-Rust-frame [`RootCall`] adapter wrapping a [`CallBody`].
struct BoundaryRootCall {
    body: Option<Box<dyn CallBody>>,
    refused: Option<String>,
    cancelled_before_start: bool,
}

impl RootCall for BoundaryRootCall {
    fn prepare(&mut self, w: &mut Worker<'_>, boot: &mut BootSlots<'_>) -> Option<TrampolineFn> {
        let body = self.body.as_mut()?;
        let ctl = Arc::clone(body.ctl());
        crate::library::debug_delay(crate::library::DebugPoint::Start);
        if !ctl.check_not_cancelled_before_start() {
            self.cancelled_before_start = true;
            return None;
        }

        let mark = w.root_mark();
        let worker_ptr = std::ptr::from_mut::<OSWorker>(w.raw_mut());
        let mut cx = Cx { worker: worker_ptr };
        let decoded = catch_unwind(AssertUnwindSafe(|| {
            body.decode(&mut cx, boot.args, boot.type_args)
        }));
        match decoded {
            Ok(Ok(())) => Some(body.trampoline()),
            Ok(Err(why)) => {
                self.refused = Some(why);
                None
            }
            Err(panic) => {
                cx.worker().pop_roots_to(mark);
                let _ = cx.worker().take_exception();
                self.refused = Some(format!(
                    "the library failed while decoding the arguments: {}",
                    panic_message(&panic)
                ));
                None
            }
        }
    }

    fn complete(mut self: Box<Self>, w: &mut Worker<'_>, end: RootCallEnd) {
        let Some(body) = self.body.take() else {
            return;
        };
        let ctl = Arc::clone(body.ctl());
        ctl.finish();

        let outcome = if self.cancelled_before_start {
            Outcome::CancelledBeforeStart
        } else if let Some(why) = self.refused.take() {
            Outcome::Refused(why)
        } else {
            match end {
                RootCallEnd::Returned(v) => Outcome::Returned(v),
                RootCallEnd::Threw {
                    value,
                    context,
                    cancelled,
                } => Outcome::Threw {
                    value,
                    context,
                    cancelled,
                },
                RootCallEnd::NotStarted => Outcome::Refused("call did not start".to_string()),
                RootCallEnd::CancelledBeforeStart => Outcome::CancelledBeforeStart,
            }
        };

        let mut cx = Cx {
            worker: std::ptr::from_mut::<OSWorker>(w.raw_mut()),
        };
        finish_guarded(&mut cx, body, outcome);
    }
}

/// Runs a non-waiting call directly on a [`Guest`] worker via `Worker::call_trampoline`.
fn run_inline_call(worker: *mut OSWorker, mut body: Box<dyn CallBody>) {
    let mut cx = Cx { worker };
    let ctl = Arc::clone(body.ctl());
    crate::library::debug_delay(crate::library::DebugPoint::Start);
    if !ctl.check_not_cancelled_before_start() {
        ctl.finish();
        finish_guarded(&mut cx, body, Outcome::CancelledBeforeStart);
        return;
    }

    let mut args: Vec<Value> = Vec::new();
    let mut type_args: Vec<Value> = Vec::new();
    let mark = cx.worker().root_mark();
    let decoded = catch_unwind(AssertUnwindSafe(|| {
        body.decode(&mut cx, &mut args, &mut type_args)
    }));
    let refused = match decoded {
        Ok(Ok(())) => None,
        Ok(Err(why)) => Some(why),
        Err(panic) => {
            cx.worker().pop_roots_to(mark);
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
        return;
    }

    let tramp = body.trampoline();

    // Register `args` and `type_args` as external roots across the inline call
    // in case a GC runs before the compiled prologue copies them.
    let ext_mark = cx.worker().external_root_mark();
    for slot in &mut args {
        unsafe { cx.worker().push_external_value_root(slot) };
    }
    for slot in &mut type_args {
        unsafe { cx.worker().push_external_value_root(slot) };
    }

    let out = {
        let mut w = cx.embed_worker();
        unsafe { w.call_trampoline(tramp, &args, &type_args) }
    };

    cx.worker().pop_external_roots_to(ext_mark);
    drop(args);
    drop(type_args);

    let outcome = match cx.worker().take_exception() {
        Some((value, context)) => {
            let cancelled = cx.embed_worker().is_cancellation(value);
            Outcome::Threw {
                value,
                context,
                cancelled,
            }
        }
        None => Outcome::Returned(out),
    };
    ctl.finish();
    finish_guarded(&mut cx, body, outcome);
}

fn finish_guarded(cx: &mut Cx, body: Box<dyn CallBody>, outcome: Outcome) {
    let mark = cx.worker().root_mark();
    let r = catch_unwind(AssertUnwindSafe(|| body.finish(cx, outcome)));
    if r.is_err() {
        cx.worker().pop_roots_to(mark);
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
