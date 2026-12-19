use std::{
    ffi::c_void,
    ptr,
    sync::{
        Arc, Condvar, Mutex, OnceLock, Weak,
        atomic::{AtomicBool, AtomicPtr, AtomicU64, AtomicUsize, Ordering, fence},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
use bex2_abi::OSWorkerHeader;
use bex2_abi::{OSWorker, ProgramInitFn, TrampolineFn};
use bex2_heap::RootVisitor;
use bex2_heap_types::Value;

use super::{
    BexScheduler, PollDispatchCtx, PollerClaimGuard, WorkerSlot, WorkerSlotGuard, force_major_gc,
    io_poller_wake_callback,
};
#[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
use crate::pkg_init::baml_rt_program_init_once;
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
use crate::pkg_init::{RootBootPayload, root_init_and_run_entry};
pub(super) use crate::stack::{
    BexStackArenaPool, BexTaskStack, LOCAL_STACK_CACHE_CAP, task_stack_usable_bytes,
};
use crate::{
    deque::ChaseLevDeque,
    park::{
        OSWorkerParker, PushIdleOutcome, SchedulerParkState, SetPollerParkedOutcome,
        VyukovMpscQueue,
    },
    pkg_init::{RustTaskTrampolineFn, program_init_trampoline},
    switch::{baml_rt_finalizer_loop_trampoline, baml_rt_task_boot_trampoline, enter_task},
    sync_primitives::Ordering as LoomOrdering,
    task::{BexTask, RunItem},
};

const PREEMPT_SLICE_NS: u64 = 10_000_000;
const PREEMPT_POLL_MS: u64 = 5;
const NETPOLL_WORKER_INTERVAL_NS: u64 = 1_000_000;
const NETPOLL_PREEMPT_MONITOR_INTERVAL_NS: u64 = 2_000_000;
const PREEMPT_EXITING: usize = 1usize << (usize::BITS - 1);
const DEFAULT_FINALIZER_SHUTDOWN_TIMEOUT_MS: u64 = 5_000;

fn finalizer_shutdown_timeout() -> Duration {
    let ms = std::env::var("BAML_FINALIZER_SHUTDOWN_TIMEOUT_MS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(DEFAULT_FINALIZER_SHUTDOWN_TIMEOUT_MS);
    Duration::from_millis(ms)
}

#[inline]
pub fn monotonic_now_ns() -> u64 {
    static ORIGIN: OnceLock<Instant> = OnceLock::new();
    let origin = ORIGIN.get_or_init(Instant::now);
    #[allow(clippy::cast_possible_truncation)]
    {
        origin.elapsed().as_nanos() as u64 + 1
    }
}

pub(super) fn default_worker_count() -> usize {
    if let Ok(raw) = std::env::var("BAML_WORKERS")
        && let Ok(parsed) = raw.parse::<usize>()
    {
        return parsed.clamp(1, 64);
    }
    thread::available_parallelism()
        .map(std::num::NonZeroUsize::get)
        .unwrap_or(1)
        .clamp(1, 64)
}

#[inline]
pub(super) fn normalize_worker_count(max_workers: usize) -> usize {
    max_workers.clamp(1, 64)
}

pub(super) fn detect_migrate_stress() -> bool {
    std::env::var("BAML_MIGRATE_STRESS")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
}

#[inline]
pub(super) fn init_task_stack(task: &mut BexTask, stack: BexTaskStack) {
    task.init_stack(stack, baml_rt_task_boot_trampoline as *const () as usize);
}

#[inline]
pub(super) fn init_finalizer_stack(task: &mut BexTask, stack: BexTaskStack) {
    task.init_stack(
        stack,
        baml_rt_finalizer_loop_trampoline as *const () as usize,
    );
}

#[inline]
#[allow(clippy::cast_possible_truncation)]
pub(super) const fn unpack_net_wait_extra(extra: usize) -> (u32, bool) {
    ((extra & 0xFFFF_FFFF) as u32, (extra >> 32) != 0)
}

pub(super) struct LocalCacheExtra {
    pub(super) poll_tick: u64,
    rng_state: u64,
}

impl LocalCacheExtra {
    pub(super) fn new(slot: usize) -> Self {
        Self {
            poll_tick: 0,
            rng_state: (slot as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1,
        }
    }

    #[inline]
    pub(super) fn next_rand(&mut self) -> usize {
        let mut x = self.rng_state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng_state = x;
        #[allow(clippy::cast_possible_truncation)]
        {
            x as usize
        }
    }
}

pub(super) struct WorkerSlotExtra {
    pub(super) next_run_item: AtomicPtr<u8>,
    pub(super) next_run_seq: AtomicU64,
    pub(super) deque: ChaseLevDeque<u8>,
    pub(super) preempt_stack_limit_ptr: AtomicPtr<AtomicUsize>,
    pub(super) preempt_guard: AtomicUsize,
}

impl WorkerSlotExtra {
    pub(super) fn new() -> Self {
        Self {
            next_run_item: AtomicPtr::new(ptr::null_mut()),
            next_run_seq: AtomicU64::new(0),
            deque: ChaseLevDeque::new(),
            preempt_stack_limit_ptr: AtomicPtr::new(ptr::null_mut()),
            preempt_guard: AtomicUsize::new(PREEMPT_EXITING),
        }
    }
}

pub(super) struct SchedulerBackend {
    pub(super) self_weak: OnceLock<Weak<BexScheduler>>,
    pub(super) max_searching: u16,
    pub(super) workers_spawned: AtomicBool,
    pub(super) preempt_mon_started: AtomicBool,
    pub(super) bg_workers: Mutex<Vec<JoinHandle<()>>>,
    pub(super) preempt_mon_handle: Mutex<Option<JoinHandle<()>>>,
    pub(super) parkers: Vec<OSWorkerParker>,
    pub(super) park_state: SchedulerParkState,
    pub(super) global_queue: VyukovMpscQueue,
    pub(super) timer_parker: OSWorkerParker,
    pub(super) timer_sleeper_parked: AtomicBool,
    pub(super) preempt_mon_lock: Mutex<bool>,
    pub(super) preempt_mon_cv: Condvar,
    pub(super) root_done: AtomicBool,
    pub(super) pinned_values: Mutex<std::collections::HashMap<u64, Vec<Value>>>,
    pub(super) next_pin_id: AtomicU64,
}

impl SchedulerBackend {
    pub(super) fn new(max_workers: usize) -> Self {
        #[allow(clippy::cast_possible_truncation)]
        let max_searching = (max_workers / 2).max(1) as u16;
        let parkers = (0..max_workers).map(|_| OSWorkerParker::new()).collect();
        Self {
            self_weak: OnceLock::new(),
            max_searching,
            workers_spawned: AtomicBool::new(max_workers <= 1),
            preempt_mon_started: AtomicBool::new(false),
            bg_workers: Mutex::new(Vec::new()),
            preempt_mon_handle: Mutex::new(None),
            parkers,
            park_state: SchedulerParkState::new(),
            global_queue: VyukovMpscQueue::new(),
            timer_parker: OSWorkerParker::new(),
            timer_sleeper_parked: AtomicBool::new(false),
            preempt_mon_lock: Mutex::new(false),
            preempt_mon_cv: Condvar::new(),
            root_done: AtomicBool::new(false),
            pinned_values: Mutex::new(std::collections::HashMap::new()),
            next_pin_id: AtomicU64::new(1),
        }
    }

    pub(super) fn bind_self(&self, sched: &Arc<BexScheduler>) {
        let _ = self.self_weak.set(Arc::downgrade(sched));
    }
}

pub(super) struct TaskTurn;

impl TaskTurn {
    #[inline]
    pub(super) fn begin(_worker: &mut OSWorker, _ws: &WorkerSlot) -> Self {
        Self
    }

    #[inline]
    #[allow(clippy::unused_self)]
    pub(super) fn mark_run_start(&self, sched: &BexScheduler, ws: &WorkerSlot) {
        if sched.backend.preempt_mon_started.load(Ordering::Relaxed) {
            ws.run_start_ns.store(monotonic_now_ns(), Ordering::Release);
        }
    }

    #[inline]
    #[allow(clippy::unused_self)]
    pub(super) fn should_yield_continuation(
        &self,
        sched: &BexScheduler,
        _worker: &mut OSWorker,
    ) -> bool {
        sched.migrate_stress && sched.max_workers > 1
    }
}

pub enum StackfulInitOutcome {
    Pending,
    Ok,
    Cancelled,
    Threw { value: Value, context: Value },
    Failed,
}

impl BexScheduler {
    #[inline]
    pub(super) unsafe fn visit_backend_gc_roots(&self, visitor: &mut dyn RootVisitor) {
        let mut pins = self
            .backend
            .pinned_values
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for vals in pins.values_mut() {
            for v in vals.iter_mut() {
                unsafe { visitor.visit_value(&raw mut *v, false) };
            }
        }
    }

    pub unsafe fn spawn_package_init_stackful(
        &self,
        worker: &mut OSWorker,
        init: ProgramInitFn,
        on_done: Box<dyn FnOnce() + Send>,
    ) -> Option<(u64, u64)> {
        let mut on_done = Some(on_done);
        let mut task_handle = 0u64;
        let fut = unsafe {
            self.spawn_child(worker, Value::NULL, |_, child| {
                child.boot_fn = program_init_trampoline as *const () as usize;
                child.boot_args_ptr = init as usize;
                child.boot_arg_count = 0;
                task_handle = child.handle();
                child.on_done = on_done.take();
            })
        };
        crate::future::value_as_future(fut)?;
        let pin_id = self.backend.next_pin_id.fetch_add(1, Ordering::Relaxed);
        {
            let mut pins = self
                .backend
                .pinned_values
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            pins.insert(pin_id, vec![fut]);
        }
        if let Some(cb) = on_done {
            cb();
        }
        Some((pin_id, task_handle))
    }

    pub unsafe fn take_package_init_outcome_stackful(
        &self,
        _worker: &OSWorker,
        pin_id: u64,
    ) -> StackfulInitOutcome {
        let fut_val = {
            let pins = self
                .backend
                .pinned_values
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let Some(vals) = pins.get(&pin_id) else {
                return StackfulInitOutcome::Failed;
            };
            vals[0]
        };
        let Some(fut_ptr) = crate::future::value_as_future(fut_val) else {
            self.release_package_init_pin(pin_id);
            return StackfulInitOutcome::Failed;
        };
        let status = unsafe { crate::future::future_status(fut_ptr) };
        if status == bex2_abi::FUTURE_PENDING {
            return StackfulInitOutcome::Pending;
        }
        let outcome = if status == bex2_heap_types::FUTURE_READY {
            StackfulInitOutcome::Ok
        } else {
            let (settled_status, value, context) =
                unsafe { crate::future::future_read_settled(fut_ptr) };
            if settled_status == bex2_heap_types::FUTURE_CANCELLED && value.is_null() {
                StackfulInitOutcome::Cancelled
            } else {
                StackfulInitOutcome::Threw { value, context }
            }
        };
        self.release_package_init_pin(pin_id);
        outcome
    }

    pub fn release_package_init_pin(&self, pin_id: u64) {
        let mut pins = self
            .backend
            .pinned_values
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        pins.remove(&pin_id);
    }

    #[inline]
    pub(super) fn on_earlier_timer_armed(&self) {
        fence(Ordering::SeqCst);
        if self
            .backend
            .park_state
            .load(LoomOrdering::SeqCst)
            .poller_parked
        {
            self.wake_poller_or_timer_sleeper();
        } else {
            self.maybe_wake_worker();
        }
    }

    #[inline]
    #[allow(clippy::unused_self)]
    pub(super) fn ensure_root_stack(
        &self,
        _slot: usize,
        _worker: &mut OSWorker,
        _task: *mut BexTask,
    ) -> bool {
        true
    }

    #[inline]
    #[allow(clippy::unused_self)]
    pub(super) const fn is_root_abandoned(&self, _task: *mut BexTask) -> bool {
        false
    }

    #[inline]
    #[allow(clippy::unused_self)]
    pub(super) unsafe fn execute_task_frames(&self, worker: &mut OSWorker, task: *mut BexTask) {
        unsafe {
            enter_task(ptr::from_mut(worker), task);
        }
    }

    pub(super) fn complete_root_task(&self, slot: usize, task: *mut BexTask) {
        let (sem_wakes, atomic_wakes) = self.release_task_resources(Some(slot), task);
        for (w, g) in sem_wakes {
            self.wake_task(w, g);
        }
        for (w, g) in atomic_wakes {
            self.wake_task(w, g);
        }
        self.backend.root_done.store(true, Ordering::SeqCst);
        self.wake_all_workers();
    }

    pub(super) fn drain_backend_queues_on_drop(&self) {
        use crate::task::NativeFutureTask;

        while let Some(item) = self.backend.global_queue.pop_one() {
            if let Some(nf) = item.as_native_future() {
                unsafe { NativeFutureTask::release_ref(nf) };
            }
        }
        for ws in &self.workers {
            if let Some(item) = RunItem::from_raw(
                ws.extra
                    .next_run_item
                    .swap(ptr::null_mut(), Ordering::AcqRel),
            ) && let Some(nf) = item.as_native_future()
            {
                unsafe { NativeFutureTask::release_ref(nf) };
            }
            while let Some(raw) = ws.extra.deque.pop_bottom() {
                if let Some(item) = RunItem::from_raw(raw)
                    && let Some(nf) = item.as_native_future()
                {
                    unsafe { NativeFutureTask::release_ref(nf) };
                }
            }
        }
    }

    #[inline]
    pub fn workers_spawned(&self) -> bool {
        self.backend.workers_spawned.load(Ordering::Acquire)
    }

    pub fn ensure_workers_started(&self) {
        let need_workers =
            !self.backend.workers_spawned.load(Ordering::Acquire) && self.max_workers > 1;
        let need_mon = !self.backend.preempt_mon_started.load(Ordering::Acquire);
        if !need_workers && !need_mon {
            return;
        }
        let Some(sched_arc) = self.backend.self_weak.get().and_then(Weak::upgrade) else {
            return;
        };
        if need_workers {
            let mut guard = self.backend.bg_workers.lock().unwrap();
            if !self.backend.workers_spawned.load(Ordering::Acquire) && self.max_workers > 1 {
                for slot in 1..self.max_workers {
                    let sched_clone = Arc::clone(&sched_arc);
                    let handle = thread::Builder::new()
                        .name(format!("bex2-os-worker-{slot}"))
                        .spawn(move || {
                            #[cfg(unix)]
                            let _alt_stack = {
                                struct ThreadAltStackGuard {
                                    _buf: Box<[u8]>,
                                }
                                impl Drop for ThreadAltStackGuard {
                                    fn drop(&mut self) {
                                        let disable = libc::stack_t {
                                            ss_sp: std::ptr::null_mut(),
                                            ss_size: 0,
                                            ss_flags: libc::SS_DISABLE,
                                        };
                                        unsafe {
                                            let _ = libc::sigaltstack(
                                                &raw const disable,
                                                std::ptr::null_mut(),
                                            );
                                        }
                                    }
                                }
                                const ALT_SIZE: usize = 256 * 1024;
                                let mut buf = vec![0u8; ALT_SIZE].into_boxed_slice();
                                let alt = libc::stack_t {
                                    ss_sp: buf.as_mut_ptr().cast(),
                                    ss_size: ALT_SIZE,
                                    ss_flags: 0,
                                };
                                unsafe {
                                    let _ = libc::sigaltstack(&raw const alt, std::ptr::null_mut());
                                }
                                ThreadAltStackGuard { _buf: buf }
                            };
                            let mut worker = OSWorker::new(Arc::clone(&sched_clone.runtime));
                            sched_clone.background_worker_loop(slot, &mut worker);
                        })
                        .expect("spawn OSWorker thread");
                    guard.push(handle);
                }
                self.backend.workers_spawned.store(true, Ordering::Release);
            }
        }
        if need_mon {
            let mut mon_guard = self.backend.preempt_mon_handle.lock().unwrap();
            if !self.backend.preempt_mon_started.load(Ordering::Acquire) {
                {
                    let mut stop = self.backend.preempt_mon_lock.lock().unwrap();
                    *stop = false;
                }
                let sched_clone = Arc::clone(&sched_arc);
                let mon_handle = thread::Builder::new()
                    .name("bex2-preempt-monitor".to_owned())
                    .spawn(move || {
                        sched_clone.preempt_monitor_loop();
                    })
                    .expect("spawn preemption monitor thread");
                *mon_guard = Some(mon_handle);
                self.backend
                    .preempt_mon_started
                    .store(true, Ordering::Release);
            }
        }
    }

    fn preempt_monitor_loop(&self) {
        let quantum = Duration::from_millis(PREEMPT_POLL_MS);
        let mut stop_guard = self.backend.preempt_mon_lock.lock().unwrap();
        loop {
            if *stop_guard {
                return;
            }
            let (g, _) = self
                .backend
                .preempt_mon_cv
                .wait_timeout(stop_guard, quantum)
                .unwrap();
            stop_guard = g;
            if *stop_guard {
                return;
            }
            drop(stop_guard);

            let drain_timed_out = {
                let d = self.finalizers.drain_deadline_ns.load(Ordering::Acquire);
                d != u64::MAX && monotonic_now_ns() >= d
            };
            if self.shutdown.load(Ordering::Acquire) || drain_timed_out {
                for slot in 0..self.max_workers {
                    if self.workers[slot].run_start_ns.load(Ordering::Acquire) != 0 {
                        self.request_preempt_slot(slot);
                    }
                }
                if drain_timed_out {
                    self.wake_all_workers();
                }
            } else if !self.is_stopping(true) {
                self.try_poll_io_from_preempt_monitor();
                self.check_and_preempt_long_runners();
            }

            stop_guard = self.backend.preempt_mon_lock.lock().unwrap();
        }
    }

    fn check_and_preempt_long_runners(&self) {
        let mut now_opt: Option<u64> = None;
        let has_expired_timer = {
            let earliest = self.min_global_timer_deadline();
            if earliest == u64::MAX {
                false
            } else {
                let now = monotonic_now_ns();
                now_opt = Some(now);
                earliest <= now
            }
        };
        if !has_expired_timer && !self.any_queued_work() {
            return;
        }
        let now = now_opt.unwrap_or_else(monotonic_now_ns);
        let mut any_running = false;
        for slot in 0..self.max_workers {
            let start = self.workers[slot].run_start_ns.load(Ordering::Acquire);
            if start != 0 {
                any_running = true;
                if now.saturating_sub(start) >= PREEMPT_SLICE_NS {
                    self.request_preempt_slot(slot);
                }
            }
        }
        if has_expired_timer && !any_running {
            self.maybe_wake_worker();
        }
    }

    fn request_preempt_slot(&self, slot: usize) {
        let ws = &self.workers[slot];
        let mut cur = ws.extra.preempt_guard.load(Ordering::Acquire);
        loop {
            if (cur & PREEMPT_EXITING) != 0 {
                return;
            }
            match ws.extra.preempt_guard.compare_exchange_weak(
                cur,
                cur + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(actual) => cur = actual,
            }
        }

        ws.preempt_requested.store(true, Ordering::Release);
        let sl_ptr = ws.extra.preempt_stack_limit_ptr.load(Ordering::Acquire);
        if !sl_ptr.is_null() {
            unsafe { (*sl_ptr).store(usize::MAX, Ordering::SeqCst) };
        }

        ws.extra.preempt_guard.fetch_sub(1, Ordering::Release);
    }

    #[inline]
    pub(super) fn should_yield(&self, slot: usize) -> bool {
        self.workers[slot].preempt_requested.load(Ordering::Acquire)
    }

    pub fn force_preempt_slot(&self, slot: usize) {
        if slot < self.max_workers {
            self.request_preempt_slot(slot);
        }
    }

    pub unsafe fn run_root_task_with_type_args(
        self: &Arc<Self>,
        worker: &mut OSWorker,
        trampoline: TrampolineFn,
        args_ptr: *const Value,
        arg_count: usize,
        type_args_ptr: *const Value,
        type_arg_count: usize,
    ) -> Value {
        self.backend.root_done.store(false, Ordering::Release);
        self.shutdown.store(false, Ordering::Release);

        let root_task = self.tasks.allocate();
        let root_stack = self.stacks.allocate_main_stack();

        unsafe {
            (*root_task).is_root = true;
            (*root_task).boot_fn = trampoline as usize;
            (*root_task).boot_args_ptr = args_ptr as usize;
            (*root_task).boot_arg_count = arg_count;
            (*root_task).boot_type_args_ptr = type_args_ptr as usize;
            (*root_task).boot_type_arg_count = type_arg_count;
            (*root_task).init_stack(
                root_stack,
                baml_rt_task_boot_trampoline as *const () as usize,
            );
        }

        self.enqueue_run_item(0, RunItem::from_bex_task(root_task));
        self.worker_loop(0, worker, true);
        self.shutdown_background_workers(worker);

        let (result, thrown_val, thrown_ctx, has_exc) = unsafe {
            (
                (*root_task).boot_out,
                (*root_task).thrown_value,
                (*root_task).thrown_context,
                (*root_task).has_exception,
            )
        };
        unsafe { self.tasks.free(root_task) };

        if has_exc != 0 {
            worker.rethrow_exception(thrown_val, thrown_ctx);
            Value::NULL
        } else {
            result
        }
    }

    pub unsafe fn run_root_task(
        self: &Arc<Self>,
        worker: &mut OSWorker,
        trampoline: TrampolineFn,
        args_ptr: *const Value,
        argc: usize,
    ) -> Value {
        unsafe {
            self.run_root_task_with_type_args(worker, trampoline, args_ptr, argc, ptr::null(), 0)
        }
    }

    #[inline]
    #[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
    fn with_fresh_direct_task_id<R>(
        worker: &mut OSWorker,
        f: impl FnOnce(&mut OSWorker) -> R,
    ) -> R {
        let prev = worker.replace_direct_task_id(0);
        let res = f(worker);
        worker.replace_direct_task_id(prev);
        res
    }

    pub unsafe fn run_program_init_once(
        self: &Arc<Self>,
        worker: &mut OSWorker,
        init_fn: ProgramInitFn,
    ) {
        if self.pkg_init.is_static_init_done() {
            return;
        }
        #[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
        {
            let Some(root_task) = (unsafe {
                self.pkg_init
                    .claim_static_init_for_root(worker, &self.tasks)
            }) else {
                return;
            };

            self.backend.root_done.store(false, Ordering::Release);
            self.shutdown.store(false, Ordering::Release);

            let root_stack = self.stacks.allocate_main_stack();

            unsafe {
                (*root_task).is_root = true;
                (*root_task).boot_fn = program_init_trampoline as *const () as usize;
                (*root_task).boot_args_ptr = init_fn as usize;
                (*root_task).boot_arg_count = 0;
                (*root_task).init_stack(
                    root_stack,
                    baml_rt_task_boot_trampoline as *const () as usize,
                );
            }

            self.enqueue_run_item(0, RunItem::from_bex_task(root_task));
            self.worker_loop(0, worker, true);
            self.shutdown_background_workers(worker);

            let (thrown_val, thrown_ctx, has_exc) = unsafe {
                (
                    (*root_task).thrown_value,
                    (*root_task).thrown_context,
                    (*root_task).has_exception,
                )
            };
            unsafe {
                self.pkg_init.complete_static_init_for_root(
                    self,
                    has_exc != 0,
                    thrown_val,
                    thrown_ctx,
                );
                self.tasks.free(root_task);
            }
            if has_exc != 0 {
                worker.rethrow_exception(thrown_val, thrown_ctx);
            }
        }
        #[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
        {
            Self::with_fresh_direct_task_id(worker, |w| {
                unsafe {
                    baml_rt_program_init_once(
                        ptr::from_mut(w).cast::<OSWorkerHeader>(),
                        Some(init_fn),
                    );
                }
            });
        }
    }

    pub unsafe fn run_rust_root_task(
        self: &Arc<Self>,
        worker: &mut OSWorker,
        entry: RustTaskTrampolineFn,
        args_ptr: *const Value,
        arg_count: usize,
    ) -> Value {
        #[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
        {
            let payload = RootBootPayload {
                entry,
                args_ptr,
                arg_count,
            };
            unsafe {
                self.run_root_task(
                    worker,
                    root_init_and_run_entry,
                    (&raw const payload).cast::<Value>(),
                    0,
                )
            }
        }
        #[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
        {
            Self::with_fresh_direct_task_id(worker, |w| {
                let mut out = Value::NULL;
                let _ = unsafe { entry(ptr::from_mut(w), args_ptr, arg_count, &raw mut out) };
                out
            })
        }
    }

    pub unsafe fn run_root_task_with_init(
        self: &Arc<Self>,
        worker: &mut OSWorker,
        init_fn: Option<ProgramInitFn>,
        trampoline: TrampolineFn,
        args_ptr: *const Value,
        arg_count: usize,
    ) -> Value {
        if let Some(init) = init_fn {
            unsafe { self.run_program_init_once(worker, init) };
            if worker.has_exception() {
                return Value::NULL;
            }
        }
        #[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
        {
            unsafe { self.run_root_task(worker, trampoline, args_ptr, arg_count) }
        }
        #[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
        {
            Self::with_fresh_direct_task_id(worker, |w| {
                let mut out = Value::NULL;
                unsafe {
                    trampoline(
                        ptr::from_mut(w).cast::<c_void>(),
                        args_ptr,
                        arg_count,
                        &raw mut out,
                        ptr::null(),
                        0,
                    );
                }
                out
            })
        }
    }

    pub fn shutdown_background_workers(&self, worker: &mut OSWorker) {
        self.shutdown.store(true, Ordering::SeqCst);
        for slot in 0..self.max_workers {
            if self.workers[slot].run_start_ns.load(Ordering::Acquire) != 0 {
                self.request_preempt_slot(slot);
            }
        }
        self.wake_all_workers();

        let worker_handles: Vec<JoinHandle<()>> = {
            let mut guard = self.backend.bg_workers.lock().unwrap();
            std::mem::take(&mut *guard)
        };
        if !worker_handles.is_empty() {
            worker.enter_idle();
            for handle in worker_handles {
                let _ = handle.join();
            }
            worker.exit_idle();
        }

        {
            let mut stop = self.backend.preempt_mon_lock.lock().unwrap();
            *stop = true;
            self.backend.preempt_mon_cv.notify_all();
        }
        let mon_handle = self.backend.preempt_mon_handle.lock().unwrap().take();
        if let Some(handle) = mon_handle {
            worker.enter_idle();
            let _ = handle.join();
            worker.exit_idle();
        }

        self.backend
            .workers_spawned
            .store(self.max_workers <= 1, Ordering::Release);
        self.backend
            .preempt_mon_started
            .store(false, Ordering::Release);
    }

    pub fn drain_finalizers_until(
        self: &Arc<Self>,
        worker: &mut OSWorker,
        target_epoch: u64,
        timeout: Duration,
    ) -> bool {
        let fq = self.runtime.heap.finalizer_queue();
        if target_epoch == 0 || fq.completed_epoch() >= target_epoch {
            return true;
        }
        let timeout_ns = u64::try_from(timeout.as_nanos()).unwrap_or(u64::MAX);
        let deadline_ns = monotonic_now_ns().saturating_add(timeout_ns);

        self.shutdown.store(false, Ordering::Release);
        self.finalizers
            .drain_deadline_ns
            .store(deadline_ns, Ordering::Release);
        self.finalizers
            .drain_target_epoch
            .store(target_epoch, Ordering::SeqCst);

        self.wake_finalizer_task();
        if !self.is_stopping(true) {
            self.worker_loop(0, worker, true);
        }

        self.finalizers
            .drain_target_epoch
            .store(0, Ordering::SeqCst);
        self.finalizers
            .drain_deadline_ns
            .store(u64::MAX, Ordering::Release);

        fq.completed_epoch() >= target_epoch
    }

    pub fn drain_all_finalizers_for_exit(self: &Arc<Self>, worker: &mut OSWorker) {
        if self.runtime.heap.has_cleanup_activity() {
            force_major_gc(worker);
            let target = self
                .runtime
                .heap
                .enqueue_all_remaining_cleanups_for_shutdown();
            if target > self.runtime.heap.finalizer_queue().completed_epoch() {
                let _ = self.drain_finalizers_until(worker, target, finalizer_shutdown_timeout());
            }
        }
        self.shutdown_background_workers(worker);
    }

    fn background_worker_loop(self: &Arc<Self>, slot: usize, worker: &mut OSWorker) {
        self.worker_loop(slot, worker, false);
    }

    fn worker_loop(self: &Arc<Self>, slot: usize, worker: &mut OSWorker, is_main: bool) {
        let _slot_guard = WorkerSlotGuard::enter(ptr::from_ref(self), slot);

        let ws = &self.workers[slot];
        ws.extra.preempt_stack_limit_ptr.store(
            ptr::from_ref(&*worker.header.stack_limit).cast_mut(),
            Ordering::Release,
        );
        ws.preempt_requested.store(false, Ordering::Release);
        ws.run_start_ns.store(0, Ordering::Release);
        ws.extra.preempt_guard.store(0, Ordering::Release);

        let mut is_searching = false;

        loop {
            if self.is_stopping(is_main) {
                break;
            }

            worker.poll_safepoint();

            self.poll_worker_timers(slot);

            if let Some(item) = self.find_runnable(slot, &mut is_searching) {
                if is_searching {
                    is_searching = false;
                    if self.backend.park_state.stop_searching() {
                        self.maybe_wake_worker();
                    }
                }
                self.execute_run_item(slot, worker, item);
                continue;
            }

            if let Some(item) = self.park_worker(slot, worker, is_main, &mut is_searching) {
                if is_searching {
                    is_searching = false;
                    if self.backend.park_state.stop_searching() {
                        self.maybe_wake_worker();
                    }
                }
                self.execute_run_item(slot, worker, item);
            }
        }

        if is_searching {
            let _ = self.backend.park_state.stop_searching();
        }
        ws.run_start_ns.store(0, Ordering::Release);
        ws.preempt_requested.store(false, Ordering::Release);
        ws.extra
            .preempt_guard
            .fetch_or(PREEMPT_EXITING, Ordering::AcqRel);
        while (ws.extra.preempt_guard.load(Ordering::Acquire) & !PREEMPT_EXITING) != 0 {
            core::hint::spin_loop();
        }
        ws.extra
            .preempt_stack_limit_ptr
            .store(ptr::null_mut(), Ordering::Release);
        self.flush_worker_local_caches(slot);
    }

    #[inline]
    pub fn enqueue_run_item(&self, slot: usize, item: RunItem) {
        if self.migrate_stress && self.max_workers > 1 {
            self.push_global(item);
            return;
        }
        if let Some(ws) = self.workers.get(slot) {
            let next_seq = ws
                .extra
                .next_run_seq
                .load(Ordering::Relaxed)
                .wrapping_add(1);
            ws.extra.next_run_seq.store(next_seq, Ordering::Relaxed);
            let displaced = ws
                .extra
                .next_run_item
                .swap(item.into_raw(), Ordering::AcqRel);
            if let Some(disp_item) = RunItem::from_raw(displaced)
                && let Err(overflow) = ws.extra.deque.push_bottom(disp_item.into_raw())
            {
                let mut spilled_raw = Vec::with_capacity(130);
                ws.extra.deque.spill_half(&mut spilled_raw);
                spilled_raw.push(overflow);
                let spilled: Vec<RunItem> = spilled_raw
                    .into_iter()
                    .filter_map(RunItem::from_raw)
                    .collect();
                self.push_global_batch(&spilled);
                return;
            }
            self.maybe_wake_worker();
        } else {
            self.push_global(item);
        }
    }

    #[inline]
    pub fn push_global(&self, item: RunItem) {
        self.backend.global_queue.push(item);
        self.maybe_wake_worker();
    }

    #[inline]
    fn push_global_batch(&self, items: &[RunItem]) {
        if items.is_empty() {
            return;
        }
        self.backend.global_queue.push_batch(items);
        self.maybe_wake_worker();
    }

    #[inline]
    fn wake_poller_or_timer_sleeper(&self) {
        if let Some((ops, state)) = self.active_io_poller() {
            unsafe { (ops.wake)(state) };
            if self.backend.timer_sleeper_parked.load(Ordering::SeqCst) {
                self.backend.timer_parker.unpark_plain();
            }
        } else {
            self.backend.timer_parker.unpark_plain();
        }
    }

    #[inline]
    pub(super) fn on_io_poller_registered(&self) {
        fence(Ordering::SeqCst);
        if self.backend.timer_sleeper_parked.load(Ordering::SeqCst) {
            self.backend.timer_parker.unpark_plain();
        }
    }

    #[inline]
    fn maybe_wake_worker(&self) {
        self.backend
            .park_state
            .maybe_wake_worker(&self.backend.parkers, || {
                self.wake_poller_or_timer_sleeper();
            });
    }

    pub(super) fn wake_all_workers(&self) {
        self.backend
            .park_state
            .wake_all_idle(&self.backend.parkers, || {
                self.wake_poller_or_timer_sleeper();
            });
    }

    fn pop_global(&self, dst_deque: Option<&ChaseLevDeque<u8>>) -> Option<RunItem> {
        if !self.backend.global_queue.has_items(Ordering::Acquire) {
            return None;
        }
        let max_extra = if !self.migrate_stress && dst_deque.is_some() {
            (self.backend.global_queue.approx_len() / self.max_workers.max(1)).min(16)
        } else {
            0
        };
        let mut overflow_item: Option<RunItem> = None;
        let first = self.backend.global_queue.pop_batch(max_extra, |extra| {
            if let Some(deque) = dst_deque {
                if let Err(unpushed) = deque.push_bottom(extra.into_raw()) {
                    overflow_item = RunItem::from_raw(unpushed);
                    return false;
                }
                true
            } else {
                false
            }
        });
        if let Some(ov) = overflow_item {
            self.backend.global_queue.push(ov);
        }
        first
    }

    fn try_poll_io_nonblocking_if_stale(&self, min_interval_ns: u64) -> Option<RunItem> {
        let (ops, state) = self.active_io_poller()?;
        if unsafe { (ops.has_waiters)(state) } == 0 {
            return None;
        }
        let now = monotonic_now_ns();
        let last = self.last_netpoll_ns.load(Ordering::Relaxed);
        if now.saturating_sub(last) < min_interval_ns {
            return None;
        }
        let _guard = PollerClaimGuard::try_claim(&self.poller_claimed)?;
        if now.saturating_sub(self.last_netpoll_ns.load(Ordering::Relaxed)) < min_interval_ns {
            return None;
        }
        self.last_netpoll_ns.store(now, Ordering::Relaxed);
        let mut ctx = PollDispatchCtx {
            sched: ptr::from_ref(self),
            push_to_global: false,
            first_item: None,
        };
        let _ = unsafe {
            (ops.poll_nonblocking)(
                state,
                io_poller_wake_callback,
                (&raw mut ctx).cast::<c_void>(),
            )
        };
        ctx.first_item
    }

    pub fn try_poll_io_from_preempt_monitor(&self) {
        let Some((ops, state)) = self.active_io_poller() else {
            return;
        };
        if unsafe { (ops.has_waiters)(state) } == 0 {
            return;
        }
        let now = monotonic_now_ns();
        let last = self.last_netpoll_ns.load(Ordering::Relaxed);
        if now.saturating_sub(last) < NETPOLL_PREEMPT_MONITOR_INTERVAL_NS {
            return;
        }
        let Some(poller_guard) = PollerClaimGuard::try_claim(&self.poller_claimed) else {
            if self.backend.timer_sleeper_parked.load(Ordering::SeqCst) {
                self.backend.timer_parker.unpark_plain();
            }
            return;
        };
        let mut did_poll = false;
        if now.saturating_sub(self.last_netpoll_ns.load(Ordering::Relaxed))
            >= NETPOLL_PREEMPT_MONITOR_INTERVAL_NS
        {
            self.last_netpoll_ns.store(now, Ordering::Relaxed);
            let mut ctx = PollDispatchCtx {
                sched: ptr::from_ref(self),
                push_to_global: true,
                first_item: None,
            };
            let _ = unsafe {
                (ops.poll_nonblocking)(
                    state,
                    io_poller_wake_callback,
                    (&raw mut ctx).cast::<c_void>(),
                )
            };
            did_poll = true;
        }
        drop(poller_guard);
        let _ = did_poll;
        if !self.backend.park_state.is_poller_parked()
            && (unsafe { (ops.has_waiters)(state) } != 0
                || self.min_global_timer_deadline() != u64::MAX)
        {
            self.maybe_wake_worker();
        }
    }

    #[inline]
    fn has_active_io_waiters(&self) -> bool {
        self.active_io_poller()
            .is_some_and(|(ops, state)| unsafe { (ops.has_waiters)(state) } != 0)
    }

    fn find_runnable(&self, slot: usize, is_searching: &mut bool) -> Option<RunItem> {
        let ws = &self.workers[slot];
        let tick = {
            let mut local = ws.local.borrow_mut();
            local.extra.poll_tick = local.extra.poll_tick.wrapping_add(1);
            local.extra.poll_tick
        };

        if let Some(item) = self.try_poll_io_nonblocking_if_stale(NETPOLL_WORKER_INTERVAL_NS) {
            return Some(item);
        }

        if tick.is_multiple_of(61) {
            if let Some(item) = self.pop_global(None) {
                return Some(item);
            }
            if let Some(item) = self.try_poll_io_nonblocking() {
                return Some(item);
            }
        }

        if let Some(rn) = RunItem::from_raw(
            ws.extra
                .next_run_item
                .swap(ptr::null_mut(), Ordering::AcqRel),
        ) {
            return Some(rn);
        }

        if let Some(raw) = ws.extra.deque.pop_bottom()
            && let Some(item) = RunItem::from_raw(raw)
        {
            return Some(item);
        }

        if let Some(item) = self.pop_global(Some(&ws.extra.deque)) {
            return Some(item);
        }

        if let Some(item) = self.try_poll_io_nonblocking() {
            return Some(item);
        }

        let n = self.workers.len();
        if n <= 1 {
            self.poll_external_timers();
            return self.pop_global(None);
        }

        if !*is_searching {
            if self
                .backend
                .park_state
                .try_start_searching(self.backend.max_searching)
            {
                *is_searching = true;
            } else {
                return self.steal_once(slot, true);
            }
        }

        for round in 0..4usize {
            if let Some(item) = self.steal_once(slot, round == 3) {
                return Some(item);
            }
            if let Some(item) = self.pop_global(Some(&ws.extra.deque)) {
                return Some(item);
            }
            self.poll_external_timers();
            if let Some(item) = self.try_poll_io_nonblocking() {
                return Some(item);
            }
            if let Some(rn) = RunItem::from_raw(
                ws.extra
                    .next_run_item
                    .swap(ptr::null_mut(), Ordering::AcqRel),
            ) {
                return Some(rn);
            }
            if let Some(raw) = ws.extra.deque.pop_bottom()
                && let Some(item) = RunItem::from_raw(raw)
            {
                return Some(item);
            }
            if round < 3 {
                for _ in 0..(4usize << round) {
                    core::hint::spin_loop();
                }
            }
        }

        None
    }

    fn steal_once(&self, slot: usize, steal_runnext: bool) -> Option<RunItem> {
        let n = self.workers.len();
        if n <= 1 {
            return None;
        }
        let ws = &self.workers[slot];
        let start = {
            let mut local = ws.local.borrow_mut();
            local.extra.next_rand() % n
        };
        let mut now_cached: Option<u64> = None;

        for offset in 0..n {
            let victim_idx = (start + offset) % n;
            if victim_idx == slot {
                continue;
            }
            let victim = &self.workers[victim_idx];

            let peer_next = victim.next_deadline_ns.load(Ordering::Acquire);
            if peer_next != u64::MAX {
                let now = *now_cached.get_or_insert_with(monotonic_now_ns);
                if peer_next <= now {
                    self.poll_worker_timers_with_now(victim_idx, now);
                }
            }

            if let Some(raw) = victim.extra.deque.steal_half_into(&ws.extra.deque, |_| {})
                && let Some(item) = RunItem::from_raw(raw)
            {
                return Some(item);
            }
            if steal_runnext {
                let candidate = victim.extra.next_run_item.load(Ordering::Acquire);
                if !candidate.is_null() {
                    let seq0 = victim.extra.next_run_seq.load(Ordering::Acquire);
                    for _ in 0..256 {
                        core::hint::spin_loop();
                    }
                    if victim.extra.next_run_seq.load(Ordering::Acquire) == seq0
                        && victim
                            .extra
                            .next_run_item
                            .compare_exchange(
                                candidate,
                                ptr::null_mut(),
                                Ordering::AcqRel,
                                Ordering::Relaxed,
                            )
                            .is_ok()
                        && let Some(rn) = RunItem::from_raw(candidate)
                    {
                        return Some(rn);
                    }
                }
            }
        }
        None
    }

    fn any_queued_work(&self) -> bool {
        if self.backend.global_queue.has_items(Ordering::SeqCst) {
            return true;
        }
        for ws in &self.workers {
            if !ws.extra.next_run_item.load(Ordering::Acquire).is_null()
                || !ws.extra.deque.is_empty()
            {
                return true;
            }
        }
        false
    }

    fn park_worker(
        &self,
        slot: usize,
        worker: &mut OSWorker,
        is_main: bool,
        is_searching: &mut bool,
    ) -> Option<RunItem> {
        if *is_searching {
            *is_searching = false;
            let was_last = self.backend.park_state.stop_searching();
            if was_last {
                fence(Ordering::SeqCst);
                if self.any_queued_work() || self.has_expired_timers() {
                    return None;
                }
            }
        }

        if self.is_stopping(is_main) || self.any_queued_work() {
            return None;
        }

        if self.has_telemetry_hooks.load(Ordering::Acquire) {
            let hook = self.telemetry_hooks.lock().unwrap().on_worker_idle;
            if let Some(f) = hook {
                f(ptr::from_mut(worker));
            }
        }

        worker.enter_idle();

        let mut bounced_off_poller_claim = false;
        if let Some(poller_guard) = PollerClaimGuard::try_claim(&self.poller_claimed) {
            if let Some((ops, state)) = self.active_io_poller() {
                match self.backend.park_state.set_poller_parked() {
                    SetPollerParkedOutcome::BecameSearching => {
                        *is_searching = true;
                        drop(poller_guard);
                        worker.exit_idle();
                        return None;
                    }
                    SetPollerParkedOutcome::Set => {
                        if self.is_stopping(is_main) || self.any_queued_work() {
                            self.backend.park_state.clear_poller_parked();
                            drop(poller_guard);
                            worker.exit_idle();
                            return None;
                        }
                        let earliest = self.min_global_timer_deadline();
                        let now = monotonic_now_ns();
                        if earliest != u64::MAX && now >= earliest {
                            self.backend.park_state.clear_poller_parked();
                            drop(poller_guard);
                            worker.exit_idle();
                            for s in 0..self.max_workers {
                                self.poll_worker_timers_with_now(s, now);
                            }
                            self.poll_external_timers_with_now(now);
                            return None;
                        }
                        let timeout_ns = if earliest == u64::MAX {
                            u64::MAX
                        } else {
                            earliest.saturating_sub(now)
                        };
                        let mut ctx = PollDispatchCtx {
                            sched: ptr::from_ref(self),
                            push_to_global: false,
                            first_item: None,
                        };
                        self.last_netpoll_ns.store(now, Ordering::Relaxed);
                        let _ = unsafe {
                            (ops.poll_blocking)(
                                state,
                                timeout_ns,
                                io_poller_wake_callback,
                                (&raw mut ctx).cast::<c_void>(),
                            )
                        };
                        let wake_now = monotonic_now_ns();
                        self.last_netpoll_ns.store(wake_now, Ordering::Relaxed);
                        self.backend.park_state.clear_poller_parked();
                        drop(poller_guard);
                        worker.exit_idle();
                        if earliest != u64::MAX && wake_now >= earliest {
                            for s in 0..self.max_workers {
                                self.poll_worker_timers_with_now(s, wake_now);
                            }
                            self.poll_external_timers_with_now(wake_now);
                        }
                        return ctx.first_item;
                    }
                }
            }
            let earliest = self.min_global_timer_deadline();
            if earliest != u64::MAX {
                match self.backend.park_state.set_poller_parked() {
                    SetPollerParkedOutcome::BecameSearching => {
                        *is_searching = true;
                        drop(poller_guard);
                        worker.exit_idle();
                        return None;
                    }
                    SetPollerParkedOutcome::Set => {
                        self.backend
                            .timer_sleeper_parked
                            .store(true, Ordering::SeqCst);
                        fence(Ordering::SeqCst);
                        let earliest_now = self.min_global_timer_deadline();
                        let now = monotonic_now_ns();
                        if self.active_io_poller().is_none()
                            && !self.is_stopping(is_main)
                            && !self.any_queued_work()
                            && earliest_now != u64::MAX
                            && earliest_now > now
                        {
                            self.backend
                                .timer_parker
                                .park_timeout(Duration::from_nanos(earliest_now - now));
                        }
                        self.backend
                            .timer_sleeper_parked
                            .store(false, Ordering::SeqCst);
                        self.backend.park_state.clear_poller_parked();
                        drop(poller_guard);
                        worker.exit_idle();
                        let wake_now = monotonic_now_ns();
                        for s in 0..self.max_workers {
                            self.poll_worker_timers_with_now(s, wake_now);
                        }
                        self.poll_external_timers_with_now(wake_now);
                        return None;
                    }
                }
            }
            drop(poller_guard);
        } else {
            bounced_off_poller_claim = true;
        }

        match self
            .backend
            .park_state
            .push_idle(slot, &self.backend.parkers)
        {
            PushIdleOutcome::BecameSearching => {
                *is_searching = true;
                worker.exit_idle();
                return None;
            }
            PushIdleOutcome::PushedIdle => {}
        }

        if self.is_stopping(is_main) {
            self.wake_all_workers();
            let woke_searching = self.backend.parkers[slot].park();
            *is_searching = woke_searching;
            worker.exit_idle();
            return None;
        }

        let needs_poller_retry = bounced_off_poller_claim
            && !self.backend.park_state.is_poller_parked()
            && !self.poller_claimed.load(Ordering::SeqCst)
            && (self.has_active_io_waiters() || self.min_global_timer_deadline() != u64::MAX);

        if self.any_queued_work() || self.has_expired_timers() || needs_poller_retry {
            if self
                .backend
                .park_state
                .try_pop_self_or_wake_top(slot, &self.backend.parkers)
            {
                *is_searching = true;
                worker.exit_idle();
                return None;
            }
        }

        let woke_searching = self.backend.parkers[slot].park();
        *is_searching = woke_searching;
        worker.exit_idle();
        None
    }

    #[inline]
    fn is_stopping(&self, is_main: bool) -> bool {
        if is_main {
            let drain_target = self.finalizers.drain_target_epoch.load(Ordering::SeqCst);
            if drain_target != 0 {
                if self.runtime.heap.finalizer_queue().completed_epoch() >= drain_target {
                    return true;
                }
                let deadline = self.finalizers.drain_deadline_ns.load(Ordering::Acquire);
                return deadline != u64::MAX && monotonic_now_ns() >= deadline;
            }
            self.backend.root_done.load(Ordering::SeqCst)
        } else {
            self.shutdown.load(Ordering::SeqCst)
        }
    }

    #[inline]
    fn has_expired_timers(&self) -> bool {
        let earliest = self.min_global_timer_deadline();
        earliest != u64::MAX && monotonic_now_ns() >= earliest
    }

    fn poll_external_timers(&self) {
        let next = self.external_next_deadline_ns.load(Ordering::Acquire);
        if next == u64::MAX {
            return;
        }
        let now = monotonic_now_ns();
        if now < next {
            return;
        }
        self.poll_external_timers_with_now(now);
    }
}
