#![cfg(not(stackless))]
#![allow(unsafe_code, clippy::cast_ptr_alignment)]

#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
use std::time::Instant;
use std::{
    alloc::{Layout, alloc_zeroed, dealloc},
    ptr::{self, NonNull},
    sync::{
        Arc, Barrier,
        atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};

#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
use bex2_abi::OS_WORKER_ANCHOR_HEAD_OFFSET;
use bex2_abi::{FUTURE_PENDING, OSWorker, Runtime, value_as_raw_ptr, value_to_parts};
use bex2_heap::{StackMaps, class_alloc_size, instance_alloc_size};
use bex2_heap_types::{
    ArenaMap, ClassKind, ClassObject, FUTURE_CANCELLED, FUTURE_READY, FutureObject, InstanceObject,
    ObjectLayout, RustPayloadKind, SharedStr, ThinPtr, TombstoneObject, TypeTag, Value,
    write_header,
};
use bex2_scheduler::{
    BexTask, BexTaskStack, CancelTokenInner, Scheduler, baml_rt_channel_deadline_ns,
    baml_rt_channel_new, baml_rt_channel_try_recv_fast, baml_rt_channel_try_send_fast,
    baml_rt_future_id, baml_rt_task_id_current, baml_rt_task_id_eq, extract_rust_handle_arc,
    future_status,
    internals::{
        BexStackArenaPool, CHANNEL_WAIT_OK, ChaseLevDeque, DEQUE_CAPACITY, IDLE_EMPTY,
        MAX_POOLED_STACKS, ParkHost, RUNTIME_STACK_RESERVE, SchedulerParkState, TRIM_BATCH,
        TaskIdInner, WaiterNode, WaiterTarget, atomic_key_id, extract_atomic_key_ids,
        extract_delay_nanos, future_link_waiter, future_read_settled, future_settle,
        future_unlink_waiter,
    },
};
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
use bex2_scheduler::{
    NATIVE_ASYNC_DONE, NATIVE_ASYNC_WAIT, NativeAsyncOps, TelemetryHooks, baml_rt_channel_capacity,
    baml_rt_channel_close, baml_rt_channel_is_closed, baml_rt_channel_last_status,
    baml_rt_channel_len, baml_rt_channel_wait, baml_rt_future_cancel,
    baml_rt_semaphore_admit_permit, baml_rt_semaphore_new, baml_rt_semaphore_wait_permit,
    baml_rt_task_id_hash, baml_rt_task_id_to_string,
    internals::{CHANNEL_WAIT_CLOSED, CHANNEL_WAIT_TIMED_OUT, ChannelInner},
    monotonic_now_ns, register_native_async_ops, wake_task_from_io,
};
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
use bex2_scheduler_test_support::{
    RustRootTask, alloc_rust_task_closure, task_async_await, task_await_future, task_call_stub,
    task_sleep_ns, task_spawn_simple, task_yield,
};

struct TestClassBox {
    ptr: NonNull<u8>,
    layout: Layout,
}

impl TestClassBox {
    fn new(name: &str, field_count: u16, kind: ClassKind) -> Self {
        let size = class_alloc_size(usize::from(field_count));
        let layout = Layout::from_size_align(size, 16).unwrap();
        let ptr = NonNull::new(unsafe { alloc_zeroed(layout) }).unwrap();
        let prefix = ptr::slice_from_raw_parts_mut(ptr.cast::<TombstoneObject>().as_ptr(), 0)
            as *mut ClassObject;
        unsafe {
            write_header(ptr.as_ptr(), ObjectLayout::Class);
            (&raw mut (*prefix).field_count).write(field_count);
            (&raw mut (*prefix).type_args).write(0);
            (&raw mut (*prefix).kind).write(kind);
            (&raw mut (*prefix).type_tag).write(TypeTag::from_raw(100));
            (&raw mut (*prefix).name).write(SharedStr::from(name));
            (&raw mut (*prefix).package).write(None);
            (&raw mut (*prefix).namespace_path).write(None);
            (&raw mut (*prefix).methods).write(ArenaMap::empty());
            (&raw mut (*prefix).cleanup).write(bex2_heap_types::ArenaOption::None);
            (&raw mut (*prefix).tags).write(bex2_heap_types::ArenaList::empty());
            (&raw mut (*prefix).rust_payload).write(RustPayloadKind::None);
        }
        Self { ptr, layout }
    }

    fn thin(&self) -> ThinPtr<ClassObject> {
        unsafe { ThinPtr::from_addr(self.ptr.cast()) }
    }

    #[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
    fn as_raw(&self) -> *const u8 {
        self.ptr.as_ptr().cast_const()
    }
}

impl Drop for TestClassBox {
    fn drop(&mut self) {
        let prefix = ptr::slice_from_raw_parts_mut(self.ptr.cast::<TombstoneObject>().as_ptr(), 0)
            as *mut ClassObject;
        unsafe {
            ptr::drop_in_place(&raw mut (*prefix).name);
            dealloc(self.ptr.as_ptr(), self.layout);
        }
    }
}

#[test]
fn task_stack_guard_page_and_bounded_pool() {
    let guard_pool = BexStackArenaPool::with_guard_pages(128 * 1024, 1, true);
    let mut stacks = Vec::new();
    for _ in 0..(MAX_POOLED_STACKS + 32) {
        let s = guard_pool.acquire_task_stack();
        assert_eq!(s.usable_size(), 128 * 1024);
        assert_eq!((s.stack_hi() as usize) % 16, 0);
        assert_eq!(
            s.stack_limit() as usize,
            (s.stack_lo() as usize) + RUNTIME_STACK_RESERVE
        );
        assert!(s.guard_size() >= 4096);
        assert_eq!(
            s.stack_lo() as usize,
            (s.guard_base() as usize) + s.guard_size()
        );
        assert!(!s.is_arena_owned());
        stacks.push(s);
    }

    for s in stacks {
        guard_pool.release(s);
    }
    assert_eq!(guard_pool.warm_count(), MAX_POOLED_STACKS);

    let main_s = guard_pool.allocate_main_stack().unwrap();
    assert_eq!(main_s.usable_size(), 8 * 1024 * 1024);
    guard_pool.release(main_s);
    assert_eq!(guard_pool.warm_count(), MAX_POOLED_STACKS);

    let arena_pool = BexStackArenaPool::with_guard_pages(128 * 1024, 1, false);
    let mut arena_stacks = Vec::new();
    for _ in 0..(MAX_POOLED_STACKS + 32) {
        let s = arena_pool.acquire_task_stack();
        assert_eq!(s.usable_size(), 128 * 1024);
        assert!(s.is_arena_owned());
        assert_eq!(s.guard_size(), 0);
        assert_eq!(
            s.stack_limit() as usize,
            (s.stack_lo() as usize) + RUNTIME_STACK_RESERVE
        );
        arena_stacks.push(s);
    }
    assert_eq!(arena_pool.arena_count(), 2);
    for s in arena_stacks {
        arena_pool.release(s);
    }
    // The excess goes back within two trims, and then there is none left to do.
    trim_now(&arena_pool);
    trim_now(&arena_pool);
    assert_eq!(arena_pool.warm_count(), MAX_POOLED_STACKS);
    assert_eq!(arena_pool.scavenged_count(), 32);
    assert_eq!(arena_pool.trim_deadline_ns(), u64::MAX);

    let direct = BexTaskStack::allocate(64 * 1024);
    assert!(direct.usable_size() >= 64 * 1024);
}

#[test]
fn a_large_trim_is_split_over_several_ticks() {
    const EXCESS: usize = 2 * TRIM_BATCH + 10;
    let pool = BexStackArenaPool::with_guard_pages(64 * 1024, 1, false);
    let stacks: Vec<_> = (0..MAX_POOLED_STACKS + EXCESS)
        .map(|_| pool.acquire_task_stack())
        .collect();
    for stack in stacks {
        pool.release(stack);
    }
    // The first trim only starts to watch which stacks go unused.
    trim_now(&pool);
    assert_eq!(pool.scavenged_count(), 0);

    // The rest does not wait for another interval.
    let due = pool.trim_deadline_ns();
    for expected in [TRIM_BATCH, 2 * TRIM_BATCH, EXCESS] {
        assert_eq!(pool.trim_deadline_ns(), due);
        pool.trim(due);
        assert_eq!(pool.scavenged_count(), expected);
    }
    assert_eq!(pool.warm_count(), MAX_POOLED_STACKS);
    assert_eq!(pool.trim_deadline_ns(), u64::MAX);
}

/// Runs the next trim of `pool` as if it were due.
fn trim_now(pool: &BexStackArenaPool) {
    assert_ne!(pool.trim_deadline_ns(), u64::MAX, "no trim is due");
    pool.trim(pool.trim_deadline_ns());
}

#[test]
fn trim_returns_only_stacks_that_went_unused() {
    const BURST: usize = MAX_POOLED_STACKS + 500;
    let pool = BexStackArenaPool::with_guard_pages(64 * 1024, 1, false);
    let burst = |count: usize| {
        let stacks: Vec<_> = (0..count).map(|_| pool.acquire_task_stack()).collect();
        // No stack is handed out twice.
        let bases: std::collections::HashSet<_> =
            stacks.iter().map(|s| s.stack_lo().addr()).collect();
        assert_eq!(bases.len(), count);
        for stack in stacks {
            // A stack whose memory was given back works like any other.
            unsafe { stack.stack_hi().sub(16).write(1) };
            pool.release(stack);
        }
    };

    burst(MAX_POOLED_STACKS);
    assert_eq!(pool.trim_deadline_ns(), u64::MAX);

    // A program that keeps using them pays for no trim.
    burst(BURST);
    for _ in 0..5 {
        trim_now(&pool);
        burst(BURST);
    }
    assert_eq!((pool.warm_count(), pool.scavenged_count()), (BURST, 0));

    // Smaller bursts leave some of them unused.
    trim_now(&pool);
    burst(BURST - 100);
    trim_now(&pool);
    assert_eq!(
        (pool.warm_count(), pool.scavenged_count()),
        (BURST - 100, 100)
    );

    // A trim before its time does nothing.
    pool.trim(pool.trim_deadline_ns() - 1);
    assert_eq!(pool.scavenged_count(), 100);

    while pool.trim_deadline_ns() != u64::MAX {
        trim_now(&pool);
    }
    assert_eq!(
        (pool.warm_count(), pool.scavenged_count()),
        (MAX_POOLED_STACKS, 500)
    );
    assert_eq!(pool.trim_deadline_ns(), u64::MAX);

    // All of them are still there.
    let arenas = pool.arena_count();
    burst(arenas * bex2_scheduler::internals::STACKS_PER_ARENA);
    assert_eq!(pool.arena_count(), arenas);
}

#[test]
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
fn nested_call_on_thread_stack_keeps_the_outer_frames() {
    unsafe extern "C" fn scribble(data: *mut std::ffi::c_void) {
        let mut buf = [0xEE_u8; 4096];
        std::hint::black_box(&mut buf);
        unsafe { *data.cast::<bool>() = true };
    }

    unsafe extern "C" fn outer(data: *mut std::ffi::c_void) {
        let (worker, intact) = unsafe { &mut *data.cast::<(*mut OSWorker, bool)>() };
        let mut buf = [0x11_u8; 4096];
        std::hint::black_box(&mut buf);
        let mut ran = false;
        unsafe { bex2_scheduler::call_on_thread_stack(*worker, scribble, (&raw mut ran).cast()) };
        *intact =
            std::hint::black_box(ran) && std::hint::black_box(&buf).iter().all(|&b| b == 0x11);
    }

    unsafe extern "C" fn root(
        worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let mut call = (worker, false);
        unsafe {
            bex2_scheduler::call_on_thread_stack(worker, outer, (&raw mut call).cast());
            *out = Value::int(i64::from(call.1));
        }
        worker
    }

    let rt = Runtime::new(1, StackMaps::empty(), ptr::null());
    let mut worker = OSWorker::new(Arc::clone(&rt));
    let sched = Scheduler::with_worker_count(rt, 1);
    let res = unsafe { sched.run_rust_root_task(&mut worker, root, ptr::null(), 0) };
    assert_eq!(
        res.as_int(),
        Some(1),
        "the nested call overwrote its caller"
    );
    sched.detach();
}

#[test]
fn chase_lev_deque_multithreaded_steal_conservation() {
    const TOTAL: usize = 8_000;
    const THIEVES: usize = 4;

    let victim = Arc::new(ChaseLevDeque::<usize>::new());
    let done = Arc::new(AtomicBool::new(false));
    let stolen_sum = Arc::new(AtomicUsize::new(0));
    let stolen_count = Arc::new(AtomicUsize::new(0));
    let barrier = Arc::new(Barrier::new(THIEVES + 1));

    let mut handles = Vec::new();
    for _ in 0..THIEVES {
        let v = Arc::clone(&victim);
        let d = Arc::clone(&done);
        let s_sum = Arc::clone(&stolen_sum);
        let s_cnt = Arc::clone(&stolen_count);
        let b = Arc::clone(&barrier);
        handles.push(thread::spawn(move || {
            let local = ChaseLevDeque::<usize>::new();
            b.wait();
            let steal = || v.steal_half_into(&local);
            loop {
                if let Some(p) = local.pop_bottom().or_else(steal) {
                    s_sum.fetch_add(p as usize, Ordering::Relaxed);
                    s_cnt.fetch_add(1, Ordering::Relaxed);
                } else if d.load(Ordering::Acquire) {
                    if let Some(p) = local.pop_bottom().or_else(steal) {
                        s_sum.fetch_add(p as usize, Ordering::Relaxed);
                        s_cnt.fetch_add(1, Ordering::Relaxed);
                    } else {
                        break;
                    }
                } else {
                    thread::yield_now();
                }
            }
        }));
    }

    barrier.wait();
    let mut owner_sum = 0usize;
    let mut owner_count = 0usize;
    let mut spilled = Vec::new();

    for i in 1..=TOTAL {
        let ptr = i as *mut usize;
        if let Err(unpushed) = victim.push_bottom(ptr) {
            spilled.extend(victim.drain_half().chain([unpushed]));
        }
        if i % 3 == 0
            && let Some(p) = victim.pop_bottom()
        {
            owner_sum += p as usize;
            owner_count += 1;
        }
    }
    while let Some(p) = victim.pop_bottom() {
        owner_sum += p as usize;
        owner_count += 1;
    }
    for p in spilled {
        owner_sum += p as usize;
        owner_count += 1;
    }
    done.store(true, Ordering::Release);

    for h in handles {
        h.join().unwrap();
    }

    let total_count = owner_count + stolen_count.load(Ordering::Acquire);
    let total_sum = owner_sum + stolen_sum.load(Ordering::Acquire);
    let expected_sum = TOTAL * (TOTAL + 1) / 2;
    assert_eq!(total_count, TOTAL);
    assert_eq!(total_sum, expected_sum);
    assert_eq!(DEQUE_CAPACITY, 256);
}

#[test]
fn await_any_waiters_leave_the_losing_future_when_the_wait_ends() {
    let rt = Runtime::new(0, StackMaps::empty(), ptr::null());
    let mut worker = OSWorker::new(Arc::clone(&rt));

    let f1_val = worker.alloc_future_val(101);
    let r_f1 = worker.push_root(f1_val);
    let f2_val = worker.alloc_future_val(102);
    let r_f2 = worker.push_root(f2_val);
    let f1 = value_as_raw_ptr(worker.get_root(r_f1)).cast::<FutureObject>();
    let f2 = value_as_raw_ptr(worker.get_root(r_f2)).cast::<FutureObject>();

    // Wait for the first of both futures.
    let fake_task = 0x1000usize as *mut BexTask;
    let winner = AtomicI64::new(-1);
    let node = |index| {
        let target = WaiterTarget::Task {
            task: fake_task,
            generation: 7,
            first_of: Some((&raw const winner, index)),
        };
        Box::into_raw(Box::new(WaiterNode::new(Value::NULL, target)))
    };
    let (n1, n2) = (node(0), node(1));
    unsafe {
        assert!(future_link_waiter(f1, n1));
        assert!(future_link_waiter(f2, n2));
    }

    let mut woken = Vec::new();
    let settled = unsafe {
        future_settle(
            worker.heap(),
            f2,
            FUTURE_READY,
            Value::int(999),
            Value::NULL,
            |t, g| {
                woken.push((t, g));
            },
        )
    };
    assert!(settled);
    assert_eq!(woken, vec![(fake_task, 7)]);
    assert_eq!(winner.load(Ordering::SeqCst), 1);

    // The waiting task wakes and ends both waits BEFORE f1 settles, so it can free
    // the nodes, and f1 keeps nothing of the wait.
    unsafe {
        assert!(!future_unlink_waiter(f2, n2), "f2 has settled");
        assert!(future_unlink_waiter(f1, n1), "f1 is still pending");
        drop(Box::from_raw(n1));
        drop(Box::from_raw(n2));
        assert_eq!((*f1).state.load(Ordering::SeqCst), FUTURE_PENDING);
    }

    // Later, loser f1 settles: it must not touch the freed node or wake the task again.
    woken.clear();
    let settled_f1 = unsafe {
        future_settle(
            worker.heap(),
            f1,
            FUTURE_CANCELLED,
            Value::NULL,
            Value::NULL,
            |t, g| {
                woken.push((t, g));
            },
        )
    };
    assert!(settled_f1);
    assert!(woken.is_empty(), "loser settlement must not double-wake");

    assert_eq!(unsafe { future_status(f2) }, FUTURE_READY);
    assert_eq!(unsafe { future_status(f1) }, FUTURE_CANCELLED);
    let (st, v, _) = unsafe { future_read_settled(f2) };
    assert_eq!(st, FUTURE_READY);
    assert_eq!(v.as_int(), Some(999));

    assert_eq!(winner.load(Ordering::SeqCst), 1);

    // Linking to an already-settled future is refused.
    let late_node = node(0);
    unsafe {
        assert!(!future_link_waiter(f2, late_node));
        drop(Box::from_raw(late_node));
    }
    assert_eq!(unsafe { future_status(f2) }, FUTURE_READY);
    assert_ne!(unsafe { future_status(f2) }, FUTURE_PENDING);
}

#[test]
fn cancel_token_dag_is_one_directional_and_cascades() {
    let parent = CancelTokenInner::new();
    let other = CancelTokenInner::new();
    let combined = CancelTokenInner::any(&[Arc::clone(&parent), Arc::clone(&other)]);
    let leaf = CancelTokenInner::new();
    CancelTokenInner::link_child(&combined, &leaf);

    let child_only = CancelTokenInner::any(&[Arc::clone(&parent)]);
    let mut wakes = Vec::new();
    assert!(child_only.fire(&mut wakes));
    assert!(!child_only.fire(&mut wakes));
    assert!(child_only.is_cancelled());
    assert!(!parent.is_cancelled());
    assert!(!combined.is_cancelled());

    assert!(other.fire(&mut wakes));
    assert!(other.is_cancelled());
    assert!(combined.is_cancelled());
    assert!(leaf.is_cancelled());
    assert!(!parent.is_cancelled());
}

#[test]
fn atomic_lock_identity_survives_moving_cheney_gc() {
    let test_class = TestClassBox::new("Account", 1, ClassKind::empty());

    let rt = Runtime::new(0, StackMaps::empty(), ptr::null());
    let mut worker = OSWorker::new(Arc::clone(&rt));
    let sched = Scheduler::with_worker_count(Arc::clone(&rt), 1);

    let inst_a = unsafe { worker.alloc_instance_val(test_class.thin()) };
    let r_a = worker.push_root(inst_a);
    let inst_b = unsafe { worker.alloc_instance_val(test_class.thin()) };
    let r_b = worker.push_root(inst_b);
    let inst_a = worker.get_root(r_a);
    let inst_b = worker.get_root(r_b);

    let id_a_before =
        unsafe { atomic_key_id(inst_a.as_object().cast::<InstanceObject>(), &rt.heap) };
    let id_b_before =
        unsafe { atomic_key_id(inst_b.as_object().cast::<InstanceObject>(), &rt.heap) };
    assert_ne!(id_a_before, 0);
    assert_ne!(id_b_before, 0);
    assert_ne!(id_a_before, id_b_before);
    assert_eq!((id_a_before % 2, id_b_before % 2), (1, 1));

    let addr_a_before = value_as_raw_ptr(worker.get_root(r_a));
    worker.collect(0);
    let inst_a_after = worker.get_root(r_a);
    assert_ne!(
        value_as_raw_ptr(inst_a_after),
        addr_a_before,
        "Cheney GC must relocate across semi-spaces"
    );
    for _ in 0..4 {
        worker.collect(0);
    }
    let inst_a_after = worker.get_root(r_a);
    let inst_b_after = worker.get_root(r_b);

    let ids_a = extract_atomic_key_ids(inst_a_after, &rt.heap);
    let ids_b = extract_atomic_key_ids(inst_b_after, &rt.heap);
    assert_eq!(ids_a, vec![id_a_before]);
    assert_eq!(ids_b, vec![id_b_before]);

    sched.detach();
}

/// `NativeAsyncOp` that another thread completes by setting `ready` and waking the task.
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
struct ExternalOp {
    ready: AtomicBool,
    /// Polls that found the operation pending.
    pending_polls: AtomicUsize,
}

#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
impl ExternalOp {
    const fn new() -> Self {
        Self {
            ready: AtomicBool::new(false),
            pending_polls: AtomicUsize::new(0),
        }
    }

    /// Installs the vtable that lets tasks await an `ExternalOp`.
    fn register_ops() {
        static OPS: NativeAsyncOps = NativeAsyncOps {
            poll: ExternalOp::poll,
            drop_op: ExternalOp::drop_op,
        };
        unsafe { register_native_async_ops(&raw const OPS) };
    }

    unsafe extern "C" fn poll(
        _worker: *mut OSWorker,
        op_ptr: *mut std::ffi::c_void,
        _out: *mut Value,
    ) -> u64 {
        let op = unsafe { &*op_ptr.cast::<ExternalOp>() };
        if op.ready.swap(false, Ordering::SeqCst) {
            return NATIVE_ASYNC_DONE;
        }
        op.pending_polls.fetch_add(1, Ordering::SeqCst);
        NATIVE_ASYNC_WAIT
    }

    unsafe extern "C" fn drop_op(_worker: *mut OSWorker, _op_ptr: *mut std::ffi::c_void) {}

    fn as_op_ptr(&'static self) -> *mut std::ffi::c_void {
        ptr::from_ref(self).cast_mut().cast()
    }
}

#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
#[test]
fn root_task_yield_sleep_async_await_and_telemetry_hooks() {
    static TELEM_SPAWN: AtomicUsize = AtomicUsize::new(0);
    static TELEM_PARK: AtomicUsize = AtomicUsize::new(0);
    static TELEM_RESUME: AtomicUsize = AtomicUsize::new(0);
    static TELEM_GC: AtomicUsize = AtomicUsize::new(0);

    fn on_spawn(_: *mut BexTask, _: *mut BexTask) {
        TELEM_SPAWN.fetch_add(1, Ordering::Relaxed);
    }
    fn on_park(_: *mut BexTask) {
        TELEM_PARK.fetch_add(1, Ordering::Relaxed);
    }
    fn on_resume(_: *mut BexTask) {
        TELEM_RESUME.fetch_add(1, Ordering::Relaxed);
    }
    fn on_gc(_: u64, _: u64, _: bex2_heap::GcStats) {
        TELEM_GC.fetch_add(1, Ordering::Relaxed);
    }

    // 3. `baml_rt_async_await` woken from an external OS thread via `wake_task_from_io`
    static IO_RESULT: AtomicI64 = AtomicI64::new(0);
    static OP: ExternalOp = ExternalOp::new();

    unsafe extern "C" fn test_root_trampoline(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _arg_count: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        worker = unsafe { task_yield(worker) };

        let t0 = Instant::now();
        worker = unsafe { task_sleep_ns(worker, 15_000_000, false) };
        assert!(
            t0.elapsed() >= Duration::from_millis(10),
            "sleep returned too early: {:?}",
            t0.elapsed()
        );

        // 3. Exercise `task_async_await` + `wake_task_from_io` from a background thread!
        let w = unsafe { &mut *worker };
        let task_ptr = w.ext.current_task.cast::<BexTask>();
        let task_gen = unsafe { (*task_ptr).generation(Ordering::Acquire) };
        let rt_ptr = Arc::as_ptr(w.runtime()) as usize;
        let task_addr = task_ptr as usize;

        let waker_thread = thread::spawn(move || {
            thread::sleep(Duration::from_millis(10));
            IO_RESULT.store(42, Ordering::Release);
            OP.ready.store(true, Ordering::SeqCst);
            unsafe {
                wake_task_from_io(
                    rt_ptr as *const Runtime,
                    task_addr as *mut BexTask,
                    task_gen,
                );
            }
        });
        (worker, _) = unsafe { task_async_await(worker, OP.as_op_ptr(), false) };
        waker_thread.join().unwrap();
        assert_eq!(IO_RESULT.load(Ordering::Acquire), 42);

        unsafe { (&mut *worker).collect(0) };

        unsafe { *out = Value::int(777) };
        worker
    }

    let rt = Runtime::new(0, StackMaps::empty(), ptr::null());
    let mut worker = OSWorker::new(Arc::clone(&rt));
    let sched = Scheduler::with_worker_count(Arc::clone(&rt), 2);
    ExternalOp::register_ops();
    sched.set_telemetry_hooks(TelemetryHooks {
        on_worker_idle: None,
        on_task_spawn: Some(on_spawn),
        on_task_park: Some(on_park),
        on_task_resume: Some(on_resume),
        on_gc_complete: Some(on_gc),
    });

    assert!(!sched.workers_spawned());

    let res =
        unsafe { sched.run_rust_root_task(&mut worker, test_root_trampoline, ptr::null(), 0) };
    assert!(!worker.has_exception());
    assert_eq!(res.as_int(), Some(777));
    assert!(TELEM_PARK.load(Ordering::Acquire) >= 2);
    assert!(TELEM_RESUME.load(Ordering::Acquire) >= 3);
    assert!(TELEM_GC.load(Ordering::Acquire) >= 1);

    sched.detach();
}

#[test]
fn cancel_token_link_child_cascades_when_parent_already_cancelled() {
    let parent = CancelTokenInner::new();
    let child = CancelTokenInner::new();
    let grandchild = CancelTokenInner::new();

    let fake_task = 0x2000usize as *mut BexTask;
    assert!(!grandchild.register_task(fake_task, 9));
    CancelTokenInner::link_child(&child, &grandchild);

    let mut initial_wakes = Vec::new();
    assert!(parent.fire(&mut initial_wakes));
    assert!(initial_wakes.is_empty());
    assert!(!child.is_cancelled());
    assert!(!grandchild.is_cancelled());

    let cascade_wakes = CancelTokenInner::link_child(&parent, &child);
    assert!(child.is_cancelled());
    assert!(grandchild.is_cancelled());
    assert_eq!(cascade_wakes, vec![(fake_task, 9)]);
}

#[test]
fn future_id_is_invariant_across_settlement_and_gc_relocation() {
    let rt = Runtime::new(0, StackMaps::empty(), ptr::null());
    let mut worker = OSWorker::new(Arc::clone(&rt));

    let f1 = worker.alloc_future_val(0x1_0000_0001);
    let r1 = worker.push_root(f1);
    let f2 = worker.alloc_future_val(0x1_0000_0002);
    let r2 = worker.push_root(f2);
    let f1 = worker.get_root(r1);
    let f2 = worker.get_root(r2);

    let (h1, p1) = value_to_parts(f1);
    let (h2, p2) = value_to_parts(f2);
    let id1_pending = unsafe { baml_rt_future_id(h1, p1) };
    let id2_pending = unsafe { baml_rt_future_id(h2, p2) };
    assert_ne!(id1_pending, 0);
    assert_ne!(id2_pending, 0);
    assert_ne!(id1_pending, id2_pending);

    let addr1_before = value_as_raw_ptr(worker.get_root(r1));
    let f1_was_nursery = worker.heap().in_nursery(addr1_before as usize);
    worker.collect(0);
    let f1_moved = worker.get_root(r1);
    if f1_was_nursery {
        assert_ne!(value_as_raw_ptr(f1_moved), addr1_before);
    }
    let (h1m, p1m) = value_to_parts(f1_moved);
    assert_eq!(unsafe { baml_rt_future_id(h1m, p1m) }, id1_pending);

    let fut1_ptr = value_as_raw_ptr(f1_moved).cast::<FutureObject>();
    assert!(unsafe {
        future_settle(
            worker.heap(),
            fut1_ptr,
            FUTURE_READY,
            Value::int(123),
            Value::NULL,
            |_, _| {},
        )
    });
    assert_eq!(unsafe { baml_rt_future_id(h1m, p1m) }, id1_pending);

    for _ in 0..4 {
        worker.collect(0);
    }
    let f1_final = worker.get_root(r1);
    let f2_final = worker.get_root(r2);
    let (h1f, p1f) = value_to_parts(f1_final);
    let (h2f, p2f) = value_to_parts(f2_final);
    assert_eq!(unsafe { baml_rt_future_id(h1f, p1f) }, id1_pending);
    assert_eq!(unsafe { baml_rt_future_id(h2f, p2f) }, id2_pending);
}

#[test]
fn atomic_lock_table_release_all_cleans_queued_tickets_and_static_instance_does_not_write_rodata() {
    let static_cls = TestClassBox::new("StaticKey", 0, ClassKind::empty());

    let rt = Runtime::new(0, StackMaps::empty(), ptr::null());
    let sched = Scheduler::with_worker_count(Arc::clone(&rt), 1);

    let inst_layout = Layout::from_size_align(instance_alloc_size(0), 16).unwrap();
    let inst_mem = NonNull::new(unsafe { alloc_zeroed(inst_layout) }).unwrap();
    let prefix = ptr::slice_from_raw_parts_mut(inst_mem.cast::<TombstoneObject>().as_ptr(), 0)
        as *mut InstanceObject;
    unsafe {
        write_header(inst_mem.as_ptr(), ObjectLayout::Instance);
        (&raw mut (*prefix).type_args).write(0);
        (&raw mut (*prefix).fields).write(0);
        (&raw mut (*prefix).type_tag).write(TypeTag::from_raw(100));
        (&raw mut (*prefix).class).write(static_cls.thin());
        (&raw mut (*prefix).identity_id).write(AtomicU32::new(0));
    }
    let static_inst = unsafe { ThinPtr::<InstanceObject>::from_addr(inst_mem.cast()) };

    let id1 = unsafe { atomic_key_id(static_inst, &rt.heap) };
    let id2 = unsafe { atomic_key_id(static_inst, &rt.heap) };
    assert_ne!(id1, 0);
    assert_eq!(id1, id2);
    // Even, as every address is. Ids of heap objects are odd, so the two never meet.
    assert_eq!(id1, inst_mem.as_ptr() as u64);
    assert_eq!(id1 % 2, 0);
    assert_eq!(
        unsafe { static_inst.as_ref().identity_id().load(Ordering::Acquire) },
        0,
        "non-heap instance identity_id must never be mutated"
    );
    unsafe { dealloc(inst_mem.as_ptr(), inst_layout) };

    let task_a = 0x3000usize as *mut BexTask;
    let task_b = 0x3100usize as *mut BexTask;
    let task_c = 0x3200usize as *mut BexTask;

    assert!(sched.admissions.enter(task_a, 1, vec![id1]).is_none());
    let ticket_b = sched
        .admissions
        .enter(task_b, 2, vec![id1])
        .expect("task_b must wait");
    let ticket_c = sched
        .admissions
        .enter(task_c, 3, vec![id1])
        .expect("task_c must wait");

    let _ = sched.admissions.release_keys_of(task_b, 2);
    assert_eq!(sched.admissions.blocked_by().len(), 1);

    let wakes = sched.admissions.exit(task_a, 1, &[id1]);
    assert_eq!(Vec::from_iter(wakes), vec![(task_c, 3)]);
    assert!(ticket_c.is_granted());
    assert!(!ticket_b.is_granted());

    sched.detach();
}

#[test]
fn extract_delay_nanos_handles_twos_complement_bigint() {
    let rt = Runtime::new(0, StackMaps::empty(), ptr::null());
    let mut worker = OSWorker::new(Arc::clone(&rt));

    assert_eq!(extract_delay_nanos(Value::int(-5)), 0);
    assert_eq!(extract_delay_nanos(Value::int(0)), 0);
    assert_eq!(extract_delay_nanos(Value::int(42)), 42);

    let zero = worker.alloc_bigint_i128_val(0);
    assert_eq!(extract_delay_nanos(zero), 0);

    let neg = worker.alloc_bigint_i128_val(-100);
    assert_eq!(extract_delay_nanos(neg), 0);

    let small = worker.alloc_bigint_i128_val(12_345);
    assert_eq!(extract_delay_nanos(small), 12_345);

    let above_i64_max = worker.alloc_bigint_i128_val(i128::from(i64::MAX) + 1);
    assert_eq!(extract_delay_nanos(above_i64_max), 1u64 << 63);

    let u64_max = worker.alloc_bigint_i128_val(i128::from(u64::MAX));
    assert_eq!(extract_delay_nanos(u64_max), u64::MAX);

    let huge = worker.alloc_bigint_i128_val(i128::from(u64::MAX) + 10);
    assert_eq!(extract_delay_nanos(huge), u64::MAX);
}

#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
#[test]
fn gc_reclaimed_permit_wakes_parked_semaphore_waiter() {
    static WAITER_PARKED: AtomicBool = AtomicBool::new(false);
    static WAITER_WOKE: AtomicBool = AtomicBool::new(false);
    static WRAPPER_CLS_ADDR: AtomicUsize = AtomicUsize::new(0);

    #[cfg(target_arch = "aarch64")]
    #[unsafe(naked)]
    unsafe extern "C" fn bridge_wait_permit(
        _worker: *mut OSWorker,
        _held_hdr: u64,
        _held_pay: u64,
        _shielded: usize,
    ) -> *mut OSWorker {
        core::arch::naked_asm!(
            "sub sp, sp, #80",
            "stp x29, x30, [sp, #0]",
            "stp x19, x21, [sp, #16]",
            "mov x29, sp",
            "mov x21, x0",
            "ldr x9, [x21, #{ANCHOR_HEAD_OFF}]",
            "str x9, [sp, #32]",
            "str x29, [sp, #40]",
            "stp xzr, xzr, [sp, #48]",
            "str xzr, [sp, #64]",
            "add x9, sp, #32",
            "str x9, [x21, #{ANCHOR_HEAD_OFF}]",
            "mov x0, x1",
            "mov x1, x2",
            "mov x2, x3",
            "bl {wait_fn}",
            "ldr x9, [sp, #32]",
            "str x9, [x21, #{ANCHOR_HEAD_OFF}]",
            "mov x0, x21",
            "ldp x19, x21, [sp, #16]",
            "ldp x29, x30, [sp, #0]",
            "add sp, sp, #80",
            "ret",
            ANCHOR_HEAD_OFF = const OS_WORKER_ANCHOR_HEAD_OFFSET,
            wait_fn = sym baml_rt_semaphore_wait_permit,
        );
    }

    #[cfg(all(target_arch = "x86_64", not(windows)))]
    #[unsafe(naked)]
    unsafe extern "C" fn bridge_wait_permit(
        _worker: *mut OSWorker,
        _held_hdr: u64,
        _held_pay: u64,
        _shielded: usize,
    ) -> *mut OSWorker {
        core::arch::naked_asm!(
            "push rbp",
            "mov rbp, rsp",
            "push rbx",
            "push r15",
            "sub rsp, 48",
            "mov r15, rdi",
            "mov r10, [r15 + {ANCHOR_HEAD_OFF}]",
            "mov [rsp + 0], r10",
            "mov [rsp + 8], rbp",
            "mov qword ptr [rsp + 16], 0",
            "mov qword ptr [rsp + 24], 0",
            "mov qword ptr [rsp + 32], 0",
            "mov [r15 + {ANCHOR_HEAD_OFF}], rsp",
            "mov rdi, rsi",
            "mov rsi, rdx",
            "mov rdx, rcx",
            "call {wait_fn}",
            "mov r10, [rsp + 0]",
            "mov [r15 + {ANCHOR_HEAD_OFF}], r10",
            "mov rax, r15",
            "add rsp, 48",
            "pop r15",
            "pop rbx",
            "pop rbp",
            "ret",
            ANCHOR_HEAD_OFF = const OS_WORKER_ANCHOR_HEAD_OFFSET,
            wait_fn = sym baml_rt_semaphore_wait_permit,
        );
    }

    #[cfg(all(target_arch = "x86_64", windows))]
    #[unsafe(naked)]
    unsafe extern "C" fn bridge_wait_permit(
        _worker: *mut OSWorker,
        _held_hdr: u64,
        _held_pay: u64,
        _shielded: usize,
    ) -> *mut OSWorker {
        core::arch::naked_asm!(
            "push rbp",
            "mov rbp, rsp",
            "push rbx",
            "push r15",
            "sub rsp, 80",
            "mov r15, rcx",
            "mov r10, [r15 + {ANCHOR_HEAD_OFF}]",
            "mov [rsp + 32], r10",
            "mov [rsp + 40], rbp",
            "mov qword ptr [rsp + 48], 0",
            "mov qword ptr [rsp + 56], 0",
            "mov qword ptr [rsp + 64], 0",
            "lea r10, [rsp + 32]",
            "mov [r15 + {ANCHOR_HEAD_OFF}], r10",
            "mov rcx, rdx",
            "mov rdx, r8",
            "mov r8, r9",
            "call {wait_fn}",
            "mov r10, [rsp + 32]",
            "mov [r15 + {ANCHOR_HEAD_OFF}], r10",
            "mov rax, r15",
            "add rsp, 80",
            "pop r15",
            "pop rbx",
            "pop rbp",
            "ret",
            ANCHOR_HEAD_OFF = const OS_WORKER_ANCHOR_HEAD_OFFSET,
            wait_fn = sym baml_rt_semaphore_wait_permit,
        );
    }

    unsafe extern "C" fn waiter_child(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _arg_count: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let sem_val = unsafe { (&*worker).get_global(0) };
        let (sem_hdr, sem_pay) = value_to_parts(sem_val);
        let mut held = Value::NULL;
        unsafe {
            let cls_raw = WRAPPER_CLS_ADDR.load(Ordering::Acquire) as *const u8;
            baml_rt_semaphore_admit_permit(worker, cls_raw, sem_hdr, sem_pay, &raw mut held);
        }
        WAITER_PARKED.store(true, Ordering::Release);
        let (held_hdr, held_pay) = value_to_parts(held);
        worker = unsafe { bridge_wait_permit(worker, held_hdr, held_pay, 0) };
        WAITER_WOKE.store(true, Ordering::Release);
        unsafe { *out = Value::int(555) };
        worker
    }

    unsafe extern "C" fn root_body(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _arg_count: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let cls_raw = WRAPPER_CLS_ADDR.load(Ordering::Acquire) as *const u8;
        let mut sem_val = Value::NULL;
        unsafe {
            baml_rt_semaphore_new(worker, cls_raw, 1, &raw mut sem_val);
            (&mut *worker).set_global(0, sem_val);
        }

        // 2. Acquire the sole permit and keep it rooted in global slot 2 ONLY until
        //    `waiter_child` has queued on the exhausted semaphore (so even under
        //    `BAML_GC_STRESS=1`, `permit1` is reclaimed AFTER `waiter_child` parks).
        {
            let sem_live = unsafe { (&*worker).get_global(0) };
            let (sem_hdr, sem_pay) = value_to_parts(sem_live);
            let mut permit1 = Value::NULL;
            unsafe {
                baml_rt_semaphore_admit_permit(worker, cls_raw, sem_hdr, sem_pay, &raw mut permit1);
                (&mut *worker).set_global(2, permit1);
            }
        }

        let clo = alloc_rust_task_closure(unsafe { &mut *worker }, waiter_child, &[]);
        let (w1, child_fut) = unsafe { task_spawn_simple(worker, clo) };
        worker = w1;
        unsafe { (&mut *worker).set_global(1, child_fut) };

        while !WAITER_PARKED.load(Ordering::Acquire) {
            worker = unsafe { task_yield(worker) };
        }
        worker = unsafe { task_yield(worker) };

        unsafe {
            (&mut *worker).set_global(2, Value::NULL);
            (&mut *worker).collect(0);
        }

        let fut_live = unsafe { (&*worker).get_global(1) };
        let (w2, res) = unsafe { task_await_future(worker, fut_live, false) };
        worker = w2;
        assert!(WAITER_WOKE.load(Ordering::Acquire));
        unsafe { *out = res };
        worker
    }

    let wrapper_class = TestClassBox::new("Wrapper", 0, ClassKind::RUST);
    WRAPPER_CLS_ADDR.store(wrapper_class.as_raw() as usize, Ordering::Release);
    WAITER_PARKED.store(false, Ordering::SeqCst);
    WAITER_WOKE.store(false, Ordering::SeqCst);

    let rt = Runtime::new(3, StackMaps::empty(), ptr::null());
    let mut worker = OSWorker::new(Arc::clone(&rt));
    let sched = Scheduler::with_worker_count(Arc::clone(&rt), 2);
    let res = unsafe { sched.run_rust_root_task(&mut worker, root_body, ptr::null(), 0) };
    assert!(!worker.has_exception());
    assert_eq!(res.as_int(), Some(555));
    sched.detach();
}

#[test]
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
fn async_await_dekker_stress_never_loses_wakeup() {
    use std::sync::atomic::AtomicUsize;

    const ITERS: usize = 2_000;
    static COMPLETED: AtomicUsize = AtomicUsize::new(0);
    static OP: ExternalOp = ExternalOp::new();
    static DONE: AtomicBool = AtomicBool::new(false);

    unsafe extern "C" fn root_body(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _arg_count: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let w = unsafe { &mut *worker };
        let task_ptr = w.ext.current_task.cast::<BexTask>();
        let task_gen = unsafe { (*task_ptr).generation(Ordering::Acquire) };
        let rt_ptr = Arc::as_ptr(w.runtime()) as usize;
        let task_addr = task_ptr as usize;

        // Dedicated OS waker thread tightly racing `wake_task_from_io` against `task_async_await`
        let waker = thread::spawn(move || {
            let mut last_seen = 0usize;
            while !DONE.load(Ordering::Acquire) {
                let cur = OP.pending_polls.load(Ordering::SeqCst);
                if cur > last_seen {
                    last_seen = cur;
                    OP.ready.store(true, Ordering::SeqCst);
                    unsafe {
                        wake_task_from_io(
                            rt_ptr as *const Runtime,
                            task_addr as *mut BexTask,
                            task_gen,
                        );
                    }
                } else {
                    std::hint::spin_loop();
                }
            }
        });

        // Each await is pending once, which releases the waker while the task parks.
        for _ in 0..ITERS {
            (worker, _) = unsafe { task_async_await(worker, OP.as_op_ptr(), false) };
            COMPLETED.fetch_add(1, Ordering::Relaxed);
        }

        DONE.store(true, Ordering::Release);
        waker.join().unwrap();
        unsafe { *out = Value::int(i64::try_from(ITERS).unwrap()) };
        worker
    }

    COMPLETED.store(0, Ordering::SeqCst);
    DONE.store(false, Ordering::SeqCst);

    ExternalOp::register_ops();
    let rt = Runtime::new(0, StackMaps::empty(), ptr::null());
    let mut worker = OSWorker::new(Arc::clone(&rt));
    let sched = Scheduler::with_worker_count(Arc::clone(&rt), 2);
    let res = unsafe { sched.run_rust_root_task(&mut worker, root_body, ptr::null(), 0) };
    assert!(!worker.has_exception());
    assert_eq!(res.as_int(), Some(i64::try_from(ITERS).unwrap()));
    assert_eq!(COMPLETED.load(Ordering::Acquire), ITERS);
    assert!(OP.pending_polls.load(Ordering::SeqCst) >= ITERS);
    sched.detach();
}

/// `NB-48`: Verifies multi-key `AdmissionTable` waiters never block unrelated free keys.
#[test]
fn nb48_atomic_lock_multi_key_nonblocking_and_canonical_nested_order() {
    let table = bex2_scheduler::internals::AdmissionTable::default();
    let task_a = 0x4000usize as *mut BexTask;
    let task_b = 0x4100usize as *mut BexTask;
    let task_c = 0x4200usize as *mut BexTask;

    assert!(table.enter(task_a, 1, vec![1]).is_none());

    let ticket_b = table
        .enter(task_b, 2, vec![1, 2])
        .expect("task_b must wait on [1, 2]");

    assert!(
        table.enter(task_c, 3, vec![2]).is_none(),
        "free key 2 must not be blocked by multi-key waiter B"
    );
    let wakes_c = table.exit(task_c, 3, &[2]);
    assert_eq!(wakes_c.into_iter().count(), 0);

    assert!(
        table.enter(task_a, 1, vec![2]).is_none(),
        "canonical nested lock 1 -> 2 must not deadlock behind waiter B on [1, 2]"
    );

    assert_eq!(table.exit(task_a, 1, &[2]).into_iter().count(), 0);
    let wakes_a = table.exit(task_a, 1, &[1]);
    assert_eq!(Vec::from_iter(wakes_a), vec![(task_b, 2)]);
    assert!(ticket_b.is_granted());

    assert_eq!(table.exit(task_b, 999, &[1, 2]).into_iter().count(), 0);
    let ticket_c2 = table
        .enter(task_c, 4, vec![1])
        .expect("key 1 still held by task_b");
    let wakes_b = table.exit(task_b, 2, &[1, 2]);
    assert_eq!(Vec::from_iter(wakes_b), vec![(task_c, 4)]);
    assert!(ticket_c2.is_granted());
}

/// A waiter for several keys holds none of them, so later arrivals can take
/// those that are free. `baml.sync.atomic` documents this.
#[test]
fn later_arrivals_can_overtake_a_waiter_for_several_keys() {
    let table = bex2_scheduler::internals::AdmissionTable::default();
    let task = |i: usize| std::ptr::without_provenance_mut::<BexTask>(i * 256);
    assert!(table.enter(task(1), 1, vec![1]).is_none());
    let both = table.enter(task(2), 1, vec![1, 2]).expect("key 1 is held");
    for i in 3..1003 {
        let (free, held) = if i % 2 == 1 { (2, 1) } else { (1, 2) };
        assert!(table.enter(task(i), 1, vec![free]).is_none());
        let holder = if i == 3 { task(1) } else { task(i - 1) };
        assert_eq!(table.exit(holder, 1, &[held]).into_iter().count(), 0);
        assert!(!both.is_granted());
    }
    let wakes = table.exit(task(1002), 1, &[1]);
    assert_eq!(Vec::from_iter(wakes), vec![(task(2), 1)]);
    assert!(both.is_granted());
}

#[test]
fn nb58_global_queue_preserves_fifo_and_conserves_items() {
    use bex2_scheduler::{
        RunItem,
        internals::{BexTaskSlab, GlobalQueue},
    };

    let slab = Arc::new(BexTaskSlab::new());
    let q = GlobalQueue::new();

    let mut pushed = Vec::with_capacity(200);
    for _ in 0..200 {
        let t = slab.allocate();
        pushed.push(t);
        q.push(RunItem::from_bex_task(t));
    }
    let mut popped = Vec::with_capacity(200);
    while let Some(item) = q.pop_one() {
        popped.push(item.as_bex_task().unwrap());
    }
    assert_eq!(popped, pushed, "the global queue must deliver exact FIFO");

    let mut batch_out = Vec::with_capacity(200);
    for &t in &pushed {
        q.push(RunItem::from_bex_task(t));
    }
    loop {
        let mut extras = Vec::new();
        let Some(first) = q.pop_batch(15, |extra| {
            extras.push(extra.as_bex_task().unwrap());
            true
        }) else {
            break;
        };
        batch_out.push(first.as_bex_task().unwrap());
        batch_out.extend(extras);
    }
    assert_eq!(
        batch_out, pushed,
        "pop_batch must preserve exact FIFO order across batches"
    );

    let mut mp_tasks: Vec<Vec<usize>> = Vec::new();
    let mut expected_set = Vec::new();
    for _ in 0..4 {
        let mut chunk = Vec::with_capacity(128);
        for _ in 0..128 {
            let t = slab.allocate() as usize;
            chunk.push(t);
            expected_set.push(t);
        }
        mp_tasks.push(chunk);
    }
    expected_set.sort_unstable();

    let q = Arc::new(GlobalQueue::new());
    let mut handles = Vec::new();
    for chunk in mp_tasks {
        let q_bg = Arc::clone(&q);
        handles.push(thread::spawn(move || {
            for addr in chunk {
                q_bg.push(RunItem::from_bex_task(addr as *mut BexTask));
            }
        }));
    }
    for h in handles {
        h.join().unwrap();
    }
    let mut seen = Vec::new();
    while let Some(item) = q.pop_one() {
        seen.push(item.as_bex_task().unwrap() as usize);
    }
    seen.sort_unstable();
    assert_eq!(seen, expected_set);

    for t in pushed {
        unsafe { slab.free(t) };
    }
    for addr in expected_set {
        unsafe { slab.free(addr as *mut BexTask) };
    }
}

#[test]
fn nb60_indexed_timer_heap_and_scheduler_cancel_timer() {
    use std::{ffi::c_void, sync::atomic::AtomicUsize};

    use bex2_scheduler::{
        internals::{TimerHeap, TimerTarget},
        monotonic_now_ns,
    };

    static FIRED: AtomicUsize = AtomicUsize::new(0);
    unsafe extern "C" fn cb(_ctx: *mut c_void) {
        FIRED.fetch_add(1, Ordering::SeqCst);
    }

    let mut heap = TimerHeap::default();
    let mut handles = Vec::new();
    for i in 0..64u64 {
        let deadline = 1_000 + ((i * 37) % 64) * 10;
        let handle = heap.push(
            deadline,
            TimerTarget::BexTask {
                task: ((usize::try_from(i).unwrap() + 1) * 16) as *mut BexTask,
                task_gen: u32::try_from(i).unwrap(),
            },
        );
        handles.push((i, deadline, handle));
    }
    assert_eq!(heap.len(), 64);

    for &(i, _, handle) in &handles {
        if i % 2 == 0 {
            assert!(heap.cancel(handle));
            assert!(!heap.cancel(handle));
        }
    }
    assert_eq!(heap.len(), 32);

    let mut expired = Vec::new();
    heap.drain_expired(u64::MAX, &mut expired);
    assert_eq!(heap.peek_deadline(), u64::MAX);
    assert_eq!(expired.len(), 32);
    let mut fired = Vec::new();
    for target in expired {
        match target {
            TimerTarget::BexTask { task_gen, .. } => {
                assert_eq!(task_gen % 2, 1);
                fired.push(handles[task_gen as usize].1);
            }
            TimerTarget::NativeCallback { .. } => panic!("unexpected callback"),
        }
    }
    assert!(fired.is_sorted(), "timers must fire in deadline order");

    FIRED.store(0, Ordering::SeqCst);
    let rt = Runtime::new(0, StackMaps::empty(), ptr::null());
    let sched = Scheduler::with_worker_count(Arc::clone(&rt), 2);
    let h = sched.arm_native_timer_cancellable(
        monotonic_now_ns().saturating_add(5_000_000),
        cb,
        ptr::null_mut(),
    );
    assert!(h.is_valid());
    assert!(
        sched.cancel_timer(h),
        "first cancel must remove armed timer"
    );
    assert!(!sched.cancel_timer(h), "second cancel must return false");
    thread::sleep(Duration::from_millis(15));
    sched.poll_expired_timers();
    assert_eq!(FIRED.load(Ordering::SeqCst), 0);
    sched.detach();
}

#[test]
fn cancelling_no_timer_leaves_the_armed_ones() {
    use bex2_scheduler::{
        TimerHandle,
        internals::{TimerTarget, Timers},
    };

    unsafe extern "C" fn callback(_: *mut std::ffi::c_void) {}
    let timers = Timers::new(1);
    let target = TimerTarget::NativeCallback {
        cb: callback,
        ctx: ptr::null_mut(),
    };
    let (handle, _) = timers.arm(0, 1, target);
    assert!(!timers.cancel(TimerHandle::NONE));
    assert!(timers.cancel(handle));
}

#[test]
fn nb50_preempt_monitor_poller_claim_wakes_idle_worker_zero_latency() {
    use std::{ffi::c_void, sync::atomic::AtomicUsize};

    use bex2_scheduler::{IoPollerOps, IoWakeCallbackFn, register_io_poller_raw};

    struct PreemptMonitorMock {
        has_waiters: AtomicBool,
        blocking_polls: AtomicUsize,
        nonblocking_polls: AtomicUsize,
        woken: AtomicBool,
    }

    unsafe extern "C" fn poll_nb(
        state: *mut c_void,
        _cb: IoWakeCallbackFn,
        _ctx: *mut c_void,
    ) -> usize {
        let m = unsafe { &*state.cast::<PreemptMonitorMock>() };
        m.nonblocking_polls.fetch_add(1, Ordering::SeqCst);
        0
    }

    unsafe extern "C" fn poll_blk(
        state: *mut c_void,
        _waker: *mut c_void,
        _timeout_ns: u64,
        _cb: IoWakeCallbackFn,
        _ctx: *mut c_void,
    ) -> usize {
        let m = unsafe { &*state.cast::<PreemptMonitorMock>() };
        m.blocking_polls.fetch_add(1, Ordering::SeqCst);
        thread::sleep(Duration::from_millis(5));
        0
    }

    unsafe extern "C" fn waker_new(state: *mut c_void) -> *mut c_void {
        state
    }

    unsafe extern "C" fn waker_free(_waker: *mut c_void) {}

    unsafe extern "C" fn wake_fn(state: *mut c_void) {
        let m = unsafe { &*state.cast::<PreemptMonitorMock>() };
        m.woken.store(true, Ordering::SeqCst);
    }

    unsafe extern "C" fn has_waiters_fn(state: *mut c_void) -> u8 {
        let m = unsafe { &*state.cast::<PreemptMonitorMock>() };
        u8::from(m.has_waiters.load(Ordering::Acquire))
    }

    static OPS: IoPollerOps = IoPollerOps {
        poll_nonblocking: poll_nb,
        poll_blocking: poll_blk,
        waker_new,
        waker_free,
        wake: wake_fn,
        has_waiters: has_waiters_fn,
    };

    // The poller is process-wide, and workers of other tests would poll it too.
    if std::env::var_os("BAML_NB50_POLLER_CHILD").is_none() {
        let exe = std::env::current_exe().expect("current test binary");
        let out = std::process::Command::new(exe)
            .env("BAML_NB50_POLLER_CHILD", "1")
            .args([
                "--exact",
                "nb50_preempt_monitor_poller_claim_wakes_idle_worker_zero_latency",
                "--nocapture",
            ])
            .output()
            .expect("spawn child test");
        assert!(
            out.status.success(),
            "child test failed:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        return;
    }

    // The process-wide poller keeps its state forever.
    let mock: &'static PreemptMonitorMock = Box::leak(Box::new(PreemptMonitorMock {
        has_waiters: AtomicBool::new(true),
        blocking_polls: AtomicUsize::new(0),
        nonblocking_polls: AtomicUsize::new(0),
        woken: AtomicBool::new(false),
    }));

    let rt = Runtime::new(0, StackMaps::empty(), ptr::null());
    let sched = Scheduler::with_worker_count(Arc::clone(&rt), 2);
    let mock_ptr = ptr::from_ref(mock).cast_mut().cast::<c_void>();
    assert!(unsafe { register_io_poller_raw(&raw const OPS, mock_ptr) });

    // Warm the process monotonic clock epoch before sleeping so at least
    // `NETPOLL_PREEMPT_MONITOR_INTERVAL_NS` (2 ms) has elapsed (`last_netpoll_ns == 0`) even
    // when running isolated in a fresh `nextest` process.
    let _ = bex2_scheduler::monotonic_now_ns();
    thread::sleep(Duration::from_millis(4));

    sched.try_poll_io_from_preempt_monitor();
    assert_eq!(mock.nonblocking_polls.load(Ordering::SeqCst), 1);

    thread::sleep(Duration::from_millis(4));
    sched.try_poll_io_from_preempt_monitor();
    assert_eq!(mock.nonblocking_polls.load(Ordering::SeqCst), 2);

    sched.detach();
}

#[test]
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
fn nb93_park_with_nonzero_rust_depth_hard_traps() {
    if std::env::var_os("BAML_NB93_TRAP_CHILD").is_some() {
        unsafe extern "C" fn park_with_rust_depth(
            worker: *mut OSWorker,
            _args: *const Value,
            _argc: usize,
            _out: *mut Value,
        ) -> *mut OSWorker {
            unsafe { (&mut *worker).ext.rust_depth = 1 };
            unsafe { task_yield(worker) }
        }

        let rt = Runtime::new(0, StackMaps::empty(), ptr::null());
        let mut worker = OSWorker::new(Arc::clone(&rt));
        let sched = Scheduler::with_worker_count(Arc::clone(&rt), 1);
        let _ =
            unsafe { sched.run_rust_root_task(&mut worker, park_with_rust_depth, ptr::null(), 0) };
        unreachable!("parking with rust_depth=1 must abort");
    }

    let exe = std::env::current_exe().expect("current test binary");
    let out = std::process::Command::new(exe)
        .env("BAML_NB93_TRAP_CHILD", "1")
        .args([
            "--exact",
            "nb93_park_with_nonzero_rust_depth_hard_traps",
            "--nocapture",
        ])
        .output()
        .expect("spawn child test");
    assert!(
        !out.status.success(),
        "child must abort when parking with rust_depth=1"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("FATAL(bex2_scheduler): invalid park state")
            && stderr.contains("rust_depth=1"),
        "expected baml_rt_park_invalid_state abort message, got:\n{stderr}"
    );
}

#[test]
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
fn rust_closure_trampoline_under_anchor_enforces_rust_depth() {
    unsafe extern "C" fn observe_depth(
        worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        if !out.is_null() {
            unsafe { *out = Value::int(i64::from((&*worker).ext.rust_depth)) };
        }
        worker
    }
    unsafe extern "C" fn park_nested(
        worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        _out: *mut Value,
    ) -> *mut OSWorker {
        assert_eq!(unsafe { (&*worker).ext.rust_depth }, 1);
        unsafe { task_yield(worker) }
    }
    unsafe extern "C" fn call_nested(
        worker: *mut OSWorker,
        args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let do_park = unsafe { (*args).as_boolean() == Some(true) };
        let fn_ptr = if do_park { park_nested } else { observe_depth };
        let clo = alloc_rust_task_closure(unsafe { &mut *worker }, fn_ptr, &[]);
        let mut res = Value::NULL;
        unsafe {
            bex2_scheduler_test_support::rust_closure_trampoline(
                worker.cast::<std::ffi::c_void>(),
                &raw const clo,
                1,
                &raw mut res,
                ptr::null(),
                0,
            );
        }
        assert_eq!(unsafe { (&*worker).ext.rust_depth }, 0);
        if !out.is_null() {
            unsafe { *out = res };
        }
        worker
    }

    let rt = Runtime::new(0, StackMaps::empty(), ptr::null());
    let mut worker = OSWorker::new(Arc::clone(&rt));
    let sched = Scheduler::with_worker_count(Arc::clone(&rt), 1);
    if std::env::var_os("BAML_RUST_CLO_TRAP_CHILD").is_some() {
        let arg = Value::boolean(true);
        let _ = unsafe { sched.run_rust_root_task(&mut worker, call_nested, &raw const arg, 1) };
        unreachable!("parking inside nested rust_closure_trampoline must abort");
    }

    let arg = Value::boolean(false);
    let res = unsafe { sched.run_rust_root_task(&mut worker, call_nested, &raw const arg, 1) };
    assert_eq!(res.as_int(), Some(1));
    assert_eq!(worker.ext.rust_depth, 0);

    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .env("BAML_RUST_CLO_TRAP_CHILD", "1")
        .args([
            "--exact",
            "rust_closure_trampoline_under_anchor_enforces_rust_depth",
            "--nocapture",
        ])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("FATAL(bex2_scheduler): invalid park state")
            && stderr.contains("rust_depth=1"),
        "got:\n{stderr}"
    );
}

#[test]
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
fn cancelled_parent_spawn_loop_skips_task_and_stack_allocation() {
    static SPAWN_HOOKS: AtomicUsize = AtomicUsize::new(0);
    static CHILD_RUNS: AtomicUsize = AtomicUsize::new(0);

    fn on_spawn(_parent: *mut BexTask, _child: *mut BexTask) {
        SPAWN_HOOKS.fetch_add(1, Ordering::SeqCst);
    }
    unsafe extern "C" fn unreachable_child(
        worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        _out: *mut Value,
    ) -> *mut OSWorker {
        CHILD_RUNS.fetch_add(1, Ordering::SeqCst);
        worker
    }
    unsafe extern "C" fn root(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let cur_task = unsafe { (&*worker).ext.current_task.cast::<BexTask>() };
        let tok = bex2_scheduler::CancelTokenInner::new();
        let mut wakes = Vec::new();
        unsafe {
            bex2_scheduler::internals::CancelNode::attach_ext_token(
                &raw mut (*cur_task).cancel,
                (*cur_task).generation(Ordering::Acquire),
                &tok,
                &mut wakes,
            );
        }
        let sched = Scheduler::from_worker(unsafe { &*worker }).unwrap();
        assert!(sched.fire_cancel_token(&tok));

        let clo = alloc_rust_task_closure(unsafe { &mut *worker }, unreachable_child, &[]);
        unsafe { (&mut *worker).set_global(0, clo) };
        let (live_before, arenas_before) = (sched.tasks.live_count(), sched.stacks.arena_count());

        for i in 0..5_000usize {
            let (w_next, fut_val) = unsafe { task_spawn_simple(worker, (&*worker).get_global(0)) };
            worker = w_next;
            let fut = bex2_scheduler::value_as_future(fut_val).unwrap();
            assert_eq!(unsafe { future_status(fut) }, FUTURE_CANCELLED);
            if i < 2 {
                unsafe { (&mut *worker).set_global(1 + i, fut_val) };
            }
        }
        assert_eq!(sched.tasks.live_count(), live_before);
        assert_eq!(sched.stacks.arena_count(), arenas_before);

        let (w1, _) = unsafe { task_await_future(worker, (&*worker).get_global(1), true) };
        worker = w1;
        let (exc1, _) = unsafe { (&mut *worker).take_exception() }.expect("fut 1 cancelled");
        unsafe { (&mut *worker).set_global(1, exc1) };
        let (w2, _) = unsafe { task_await_future(worker, (&*worker).get_global(2), true) };
        worker = w2;
        let (exc2, _) = unsafe { (&mut *worker).take_exception() }.expect("fut 2 cancelled");
        let exc1_live = unsafe { (&*worker).get_global(1) };
        assert!(exc1_live.is_panic() && exc2.is_panic());
        assert_ne!(
            exc1_live.to_words(),
            exc2.to_words(),
            "awaited cancelled futures must not alias a single mutable Cancelled instance"
        );
        if !out.is_null() {
            unsafe { *out = Value::int(5_000) };
        }
        worker
    }

    SPAWN_HOOKS.store(0, Ordering::SeqCst);
    CHILD_RUNS.store(0, Ordering::SeqCst);
    let rt = Runtime::new(3, StackMaps::empty(), ptr::null());
    let mut worker = OSWorker::new(Arc::clone(&rt));
    let sched = Scheduler::with_worker_count(Arc::clone(&rt), 1);
    sched.set_telemetry_hooks(TelemetryHooks {
        on_task_spawn: Some(on_spawn),
        ..TelemetryHooks::default()
    });
    let res = unsafe { sched.run_rust_root_task(&mut worker, root, ptr::null(), 0) };
    assert_eq!(res.as_int(), Some(5_000));
    assert_eq!(SPAWN_HOOKS.load(Ordering::SeqCst), 0);
    assert_eq!(CHILD_RUNS.load(Ordering::SeqCst), 0);
    assert_eq!(sched.stacks.arena_count(), 0);
}

#[test]
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
fn native_future_lifecycle_self_waker_shutdown_and_no_waker_drop() {
    use std::{
        future::Future,
        pin::Pin,
        task::{Context, Poll, Waker},
    };

    static SELF_POLLED: AtomicBool = AtomicBool::new(false);
    static SELF_DROPPED: AtomicUsize = AtomicUsize::new(0);
    static ORPHAN_DROPPED: AtomicUsize = AtomicUsize::new(0);

    struct SelfWakingFuture(Option<Waker>);
    impl Future for SelfWakingFuture {
        type Output = ();
        fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
            self.0 = Some(cx.waker().clone());
            SELF_POLLED.store(true, Ordering::SeqCst);
            Poll::Pending
        }
    }
    impl Drop for SelfWakingFuture {
        fn drop(&mut self) {
            SELF_DROPPED.fetch_add(1, Ordering::SeqCst);
        }
    }

    struct SchedOwningNoWakerFuture(Option<Arc<Scheduler>>);
    impl Future for SchedOwningNoWakerFuture {
        type Output = ();
        fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<()> {
            Poll::Pending
        }
    }
    impl Drop for SchedOwningNoWakerFuture {
        fn drop(&mut self) {
            let _ = self.0.take();
            ORPHAN_DROPPED.fetch_add(1, Ordering::SeqCst);
        }
    }

    SELF_POLLED.store(false, Ordering::SeqCst);
    SELF_DROPPED.store(0, Ordering::SeqCst);
    ORPHAN_DROPPED.store(0, Ordering::SeqCst);

    let rt = Runtime::new(0, StackMaps::empty(), ptr::null());
    let mut worker = OSWorker::new(Arc::clone(&rt));
    {
        let sched = Scheduler::with_worker_count(Arc::clone(&rt), 2);
        drop(sched.spawn_native_future(SelfWakingFuture(None)));
        drop(sched.spawn_native_future(SchedOwningNoWakerFuture(Some(Arc::clone(&sched)))));

        let deadline = Instant::now() + Duration::from_secs(2);
        while (!SELF_POLLED.load(Ordering::SeqCst) || ORPHAN_DROPPED.load(Ordering::SeqCst) == 0)
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(SELF_POLLED.load(Ordering::SeqCst));
        assert_eq!(ORPHAN_DROPPED.load(Ordering::SeqCst), 1);
        assert_eq!(SELF_DROPPED.load(Ordering::SeqCst), 0);
        sched.shutdown_background_workers(&mut worker);
        assert_eq!(Arc::strong_count(&sched), 1);
    }
    assert_eq!(SELF_DROPPED.load(Ordering::SeqCst), 1);
}

#[test]
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
fn native_future_double_panic_payload_does_not_unwind() {
    use std::{
        future::Future,
        pin::Pin,
        task::{Context, Poll},
    };

    static SURVIVOR_RAN: AtomicBool = AtomicBool::new(false);
    struct PanickingPayload;
    impl Drop for PanickingPayload {
        fn drop(&mut self) {
            panic!("secondary panic while dropping panic payload");
        }
    }
    struct DoublePanicFuture;
    impl Future for DoublePanicFuture {
        type Output = ();
        fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<()> {
            std::panic::panic_any(PanickingPayload);
        }
    }

    SURVIVOR_RAN.store(false, Ordering::SeqCst);
    let rt = Runtime::new(0, StackMaps::empty(), ptr::null());
    let mut worker = OSWorker::new(Arc::clone(&rt));
    let sched = Scheduler::with_worker_count(Arc::clone(&rt), 2);
    let h_bad = sched.spawn_native_future(DoublePanicFuture);
    let h_ok = sched.spawn_native_future(async {
        SURVIVOR_RAN.store(true, Ordering::SeqCst);
    });
    let deadline = Instant::now() + Duration::from_secs(2);
    while (!h_bad.is_completed() || !h_ok.is_completed()) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(h_bad.is_completed() && h_ok.is_completed() && SURVIVOR_RAN.load(Ordering::SeqCst));
    sched.shutdown_background_workers(&mut worker);
}

#[cfg(target_arch = "aarch64")]
#[unsafe(naked)]
unsafe extern "C" fn bridge_channel_wait(
    _worker: *mut OSWorker,
    _val_hdr: u64,
    _val_pay: u64,
    _ch_pay: u64,
    _flags: usize,
    _deadline_ns: usize,
    _out_val: *mut Value,
) -> *mut OSWorker {
    core::arch::naked_asm!(
        "sub sp, sp, #80",
        "stp x29, x30, [sp, #0]",
        "mov x29, sp",
        "stp x19, x21, [sp, #16]",
        "mov x21, x0",
        "mov x19, x6",
        "ldr x9, [x21, #{ANCHOR_HEAD_OFF}]",
        "str x9, [sp, #32]",
        "str x29, [sp, #40]",
        "str xzr, [sp, #48]",
        "str xzr, [sp, #56]",
        "str xzr, [sp, #64]",
        "add x9, sp, #32",
        "str x9, [x21, #{ANCHOR_HEAD_OFF}]",
        "mov x0, x1",
        "mov x1, x2",
        "mov x2, x3",
        "mov x3, x4",
        "mov x4, x5",
        "bl {wait_fn}",
        "cbz x19, 1f",
        "stp x0, x1, [x19, #0]",
        "1:",
        "ldr x9, [sp, #32]",
        "str x9, [x21, #{ANCHOR_HEAD_OFF}]",
        "mov x0, x21",
        "ldp x19, x21, [sp, #16]",
        "ldp x29, x30, [sp, #0]",
        "add sp, sp, #80",
        "ret",
        ANCHOR_HEAD_OFF = const OS_WORKER_ANCHOR_HEAD_OFFSET,
        wait_fn = sym baml_rt_channel_wait,
    );
}

#[cfg(all(target_arch = "x86_64", not(windows)))]
#[unsafe(naked)]
unsafe extern "C" fn bridge_channel_wait(
    _worker: *mut OSWorker,
    _val_hdr: u64,
    _val_pay: u64,
    _ch_pay: u64,
    _flags: usize,
    _deadline_ns: usize,
    _out_val: *mut Value,
) -> *mut OSWorker {
    core::arch::naked_asm!(
        "push rbp",
        "mov rbp, rsp",
        "push rbx",
        "push r15",
        "sub rsp, 48",
        "mov r15, rdi",
        "mov rbx, [rbp + 16]",
        "mov r10, [r15 + {ANCHOR_HEAD_OFF}]",
        "mov [rsp + 0], r10",
        "mov [rsp + 8], rbp",
        "mov qword ptr [rsp + 16], 0",
        "mov qword ptr [rsp + 24], 0",
        "mov qword ptr [rsp + 32], 0",
        "mov [r15 + {ANCHOR_HEAD_OFF}], rsp",
        "mov rdi, rsi",
        "mov rsi, rdx",
        "mov rdx, rcx",
        "mov rcx, r8",
        "mov r8, r9",
        "call {wait_fn}",
        "test rbx, rbx",
        "jz 1f",
        "mov [rbx + 0], rax",
        "mov [rbx + 8], rdx",
        "1:",
        "mov r10, [rsp + 0]",
        "mov [r15 + {ANCHOR_HEAD_OFF}], r10",
        "mov rax, r15",
        "add rsp, 48",
        "pop r15",
        "pop rbx",
        "pop rbp",
        "ret",
        ANCHOR_HEAD_OFF = const OS_WORKER_ANCHOR_HEAD_OFFSET,
        wait_fn = sym baml_rt_channel_wait,
    );
}

#[cfg(all(target_arch = "x86_64", windows))]
#[unsafe(naked)]
unsafe extern "C" fn bridge_channel_wait(
    _worker: *mut OSWorker,
    _val_hdr: u64,
    _val_pay: u64,
    _ch_pay: u64,
    _flags: usize,
    _deadline_ns: usize,
    _out_val: *mut Value,
) -> *mut OSWorker {
    core::arch::naked_asm!(
        "push rbp",
        "mov rbp, rsp",
        "push rbx",
        "push r15",
        "sub rsp, 96",
        "mov r15, rcx",
        "mov rbx, [rbp + 64]",
        "mov r10, [r15 + {ANCHOR_HEAD_OFF}]",
        "mov [rsp + 48], r10",
        "mov [rsp + 56], rbp",
        "mov qword ptr [rsp + 64], 0",
        "mov qword ptr [rsp + 72], 0",
        "mov qword ptr [rsp + 80], 0",
        "lea r10, [rsp + 48]",
        "mov [r15 + {ANCHOR_HEAD_OFF}], r10",
        "mov rcx, rdx",
        "mov rdx, r8",
        "mov r8, r9",
        "mov r9, [rbp + 48]",
        "mov rax, [rbp + 56]",
        "mov [rsp + 32], rax",
        "call {wait_fn}",
        "test rbx, rbx",
        "jz 1f",
        "mov [rbx + 0], rax",
        "mov [rbx + 8], rdx",
        "1:",
        "mov r10, [rsp + 48]",
        "mov [r15 + {ANCHOR_HEAD_OFF}], r10",
        "mov rax, r15",
        "add rsp, 96",
        "pop r15",
        "pop rbx",
        "pop rbp",
        "ret",
        ANCHOR_HEAD_OFF = const OS_WORKER_ANCHOR_HEAD_OFFSET,
        wait_fn = sym baml_rt_channel_wait,
    );
}

#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
unsafe fn helper_channel_new(worker: *mut OSWorker, cls_raw: *const u8, cap: i64) -> Value {
    let (ty_h, ty_p) = value_to_parts(Value::NULL);
    let mut ch = Value::NULL;
    unsafe { baml_rt_channel_new(worker, cls_raw, cap, ty_h, ty_p, &raw mut ch) };
    ch
}

#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
unsafe fn helper_spawn_global(
    worker: *mut OSWorker,
    f: unsafe extern "C" fn(*mut OSWorker, *const Value, usize, *mut Value) -> *mut OSWorker,
    slot: usize,
) -> *mut OSWorker {
    let clo = alloc_rust_task_closure(unsafe { &mut *worker }, f, &[]);
    let (w, fut) = unsafe { task_spawn_simple(worker, clo) };
    unsafe { (&mut *w).set_global(slot, fut) };
    w
}

#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
unsafe fn helper_await_global(worker: *mut OSWorker, slot: usize) -> (*mut OSWorker, Value) {
    let fut = unsafe { (&*worker).get_global(slot) };
    unsafe { task_await_future(worker, fut, false) }
}

#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
unsafe fn helper_wait_waiters(
    mut worker: *mut OSWorker,
    ch_slot: usize,
    is_send: bool,
    min_count: usize,
) -> *mut OSWorker {
    let ch = unsafe { (&*worker).get_global(ch_slot) };
    let ch_arc = extract_rust_handle_arc::<ChannelInner>(ch).expect("ChannelInner");
    let deadline = Instant::now() + Duration::from_secs(2);
    while ch_arc.parked_waiter_count(is_send) < min_count {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {min_count} waiters to park"
        );
        worker = unsafe { task_yield(worker) };
    }
    worker
}

#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
fn run_rust_class_test(
    class_name: &str,
    cls_addr: &AtomicUsize,
    globals: usize,
    root_body: unsafe extern "C" fn(
        *mut OSWorker,
        *const Value,
        usize,
        *mut Value,
    ) -> *mut OSWorker,
    expected: i64,
) {
    let cls_box = TestClassBox::new(class_name, 0, ClassKind::RUST);
    cls_addr.store(cls_box.ptr.as_ptr() as usize, Ordering::Release);
    let rt = Runtime::new(globals, StackMaps::empty(), ptr::null());
    let mut worker = OSWorker::new(Arc::clone(&rt));
    let sched = Scheduler::with_worker_count(Arc::clone(&rt), 4);
    let result = unsafe { sched.run_rust_root_task(&mut worker, root_body, ptr::null(), 0) };
    assert!(!worker.has_exception());
    assert_eq!(result.as_int(), Some(expected));
    sched.shutdown_background_workers(&mut worker);
}

#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
unsafe fn helper_channel_send(
    mut worker: *mut OSWorker,
    ch: Value,
    val: Value,
    deadline_ns: u64,
) -> (*mut OSWorker, u8) {
    let (ch_hdr, ch_pay) = value_to_parts(ch);
    let (val_hdr, val_pay) = value_to_parts(val);
    let fast = unsafe { baml_rt_channel_try_send_fast(worker, ch_hdr, ch_pay, val_hdr, val_pay) };
    if fast == i64::from(CHANNEL_WAIT_OK) || fast == i64::from(CHANNEL_WAIT_CLOSED) {
        return (worker, u8::try_from(fast).unwrap());
    }
    let mut ignored = Value::NULL;
    worker = unsafe {
        bridge_channel_wait(
            worker,
            val_hdr,
            val_pay,
            ch_pay,
            1,
            usize::try_from(deadline_ns).unwrap(),
            &raw mut ignored,
        )
    };
    let status = u8::try_from(unsafe { baml_rt_channel_last_status(worker) }).unwrap();
    (worker, status)
}

#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
unsafe fn helper_channel_recv(
    mut worker: *mut OSWorker,
    ch: Value,
    deadline_ns: u64,
) -> (*mut OSWorker, u8, Value) {
    let (ch_hdr, ch_pay) = value_to_parts(ch);
    let mut out = Value::NULL;
    let fast = unsafe { baml_rt_channel_try_recv_fast(worker, ch_hdr, ch_pay, &raw mut out) };
    if fast == i64::from(CHANNEL_WAIT_OK) || fast == i64::from(CHANNEL_WAIT_CLOSED) {
        return (worker, u8::try_from(fast).unwrap(), out);
    }
    worker = unsafe {
        bridge_channel_wait(
            worker,
            0,
            0,
            ch_pay,
            0,
            usize::try_from(deadline_ns).unwrap(),
            &raw mut out,
        )
    };
    let status = u8::try_from(unsafe { baml_rt_channel_last_status(worker) }).unwrap();
    (worker, status, out)
}

#[test]
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
fn channel_bounded_unbounded_rendezvous_fifo_and_backpressure() {
    static CH_CLS_ADDR: AtomicUsize = AtomicUsize::new(0);
    static RENDEZVOUS_SENT: AtomicBool = AtomicBool::new(false);

    unsafe extern "C" fn bounded_producer(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _arg_count: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        for i in 0..32i64 {
            let ch = unsafe { (&*worker).get_global(0) };
            let (w, st) = unsafe { helper_channel_send(worker, ch, Value::int(i), 0) };
            worker = w;
            assert_eq!(st, CHANNEL_WAIT_OK);
        }
        unsafe { *out = Value::int(32) };
        worker
    }

    unsafe extern "C" fn rendezvous_sender(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _arg_count: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let ch = unsafe { (&*worker).get_global(1) };
        let (w, st) = unsafe { helper_channel_send(worker, ch, Value::int(777), 0) };
        worker = w;
        assert_eq!(st, CHANNEL_WAIT_OK);
        RENDEZVOUS_SENT.store(true, Ordering::Release);
        unsafe { *out = Value::int(1) };
        worker
    }

    unsafe extern "C" fn root_body(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _arg_count: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let cls_raw = CH_CLS_ADDR.load(Ordering::Acquire) as *const u8;

        let unb = unsafe { helper_channel_new(worker, cls_raw, -1) };
        let (uh, up) = value_to_parts(unb);
        let mut cap_v = Value::int(-1);
        unsafe { baml_rt_channel_capacity(uh, up, &raw mut cap_v) };
        assert!(cap_v.is_null());
        for i in 10..20i64 {
            let (vh, vp) = value_to_parts(Value::int(i));
            assert_eq!(
                unsafe { baml_rt_channel_try_send_fast(worker, uh, up, vh, vp) },
                i64::from(CHANNEL_WAIT_OK)
            );
        }
        assert_eq!(unsafe { baml_rt_channel_len(uh, up) }, 10);
        for i in 10..20i64 {
            let mut got = Value::NULL;
            assert_eq!(
                unsafe { baml_rt_channel_try_recv_fast(worker, uh, up, &raw mut got) },
                i64::from(CHANNEL_WAIT_OK)
            );
            assert_eq!(got.as_int(), Some(i));
        }
        assert_eq!(unsafe { baml_rt_channel_len(uh, up) }, 0);

        let bch = unsafe { helper_channel_new(worker, cls_raw, 2) };
        let (bh, bp) = value_to_parts(bch);
        unsafe { baml_rt_channel_capacity(bh, bp, &raw mut cap_v) };
        assert_eq!(cap_v.as_int(), Some(2));
        unsafe { (&mut *worker).set_global(0, bch) };
        worker = unsafe { helper_spawn_global(worker, bounded_producer, 2) };

        for expected in 0..32i64 {
            let ch = unsafe { (&*worker).get_global(0) };
            let (w, st, val) = unsafe { helper_channel_recv(worker, ch, 0) };
            worker = w;
            assert_eq!(st, CHANNEL_WAIT_OK);
            assert_eq!(val.as_int(), Some(expected));
        }
        let (w2, p_res) = unsafe { helper_await_global(worker, 2) };
        worker = w2;
        assert_eq!(p_res.as_int(), Some(32));

        let rch = unsafe { helper_channel_new(worker, cls_raw, 0) };
        let (rh, rp) = value_to_parts(rch);
        unsafe { baml_rt_channel_capacity(rh, rp, &raw mut cap_v) };
        assert_eq!(cap_v.as_int(), Some(0));
        let (v1h, v1p) = value_to_parts(Value::int(1));
        assert_eq!(
            unsafe { baml_rt_channel_try_send_fast(worker, rh, rp, v1h, v1p) },
            i64::from(CHANNEL_WAIT_TIMED_OUT)
        );
        let mut tmp = Value::NULL;
        assert_eq!(
            unsafe { baml_rt_channel_try_recv_fast(worker, rh, rp, &raw mut tmp) },
            i64::from(CHANNEL_WAIT_TIMED_OUT)
        );

        unsafe { (&mut *worker).set_global(1, rch) };
        RENDEZVOUS_SENT.store(false, Ordering::Release);
        worker = unsafe { helper_spawn_global(worker, rendezvous_sender, 3) };

        let mut received = Value::NULL;
        loop {
            let (ch_h, ch_p) = value_to_parts(unsafe { (&*worker).get_global(1) });
            if unsafe { baml_rt_channel_try_recv_fast(worker, ch_h, ch_p, &raw mut received) }
                == i64::from(CHANNEL_WAIT_OK)
            {
                break;
            }
            worker = unsafe { task_yield(worker) };
        }
        assert_eq!(received.as_int(), Some(777));
        let (w4, r_res) = unsafe { helper_await_global(worker, 3) };
        worker = w4;
        assert_eq!(r_res.as_int(), Some(1));
        assert!(RENDEZVOUS_SENT.load(Ordering::Acquire));

        unsafe { *out = Value::int(100) };
        worker
    }

    run_rust_class_test("Channel", &CH_CLS_ADDR, 4, root_body, 100);
}

#[test]
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
fn channel_close_wakes_parked_senders_and_drains_buffered_items() {
    static CH_CLS_ADDR: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn blocked_sender(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _arg_count: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let ch = unsafe { (&*worker).get_global(0) };
        let (w, st) = unsafe { helper_channel_send(worker, ch, Value::int(999), 0) };
        worker = w;
        assert_eq!(st, CHANNEL_WAIT_CLOSED);
        unsafe { *out = Value::int(1) };
        worker
    }

    unsafe extern "C" fn root_body(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _arg_count: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let cls_raw = CH_CLS_ADDR.load(Ordering::Acquire) as *const u8;
        let ch = unsafe { helper_channel_new(worker, cls_raw, 2) };
        unsafe { (&mut *worker).set_global(0, ch) };

        for v in [10i64, 20] {
            let ch = unsafe { (&*worker).get_global(0) };
            let (w, st) = unsafe { helper_channel_send(worker, ch, Value::int(v), 0) };
            worker = w;
            assert_eq!(st, CHANNEL_WAIT_OK);
        }

        worker = unsafe { helper_spawn_global(worker, blocked_sender, 1) };
        worker = unsafe { helper_spawn_global(worker, blocked_sender, 2) };
        worker = unsafe { helper_wait_waiters(worker, 0, true, 2) };

        let (ch_h, ch_p) = value_to_parts(unsafe { (&*worker).get_global(0) });
        assert_eq!(unsafe { baml_rt_channel_is_closed(ch_h, ch_p) }, 0);
        unsafe { baml_rt_channel_close(worker, ch_h, ch_p) };
        unsafe { baml_rt_channel_close(worker, ch_h, ch_p) };
        assert_eq!(unsafe { baml_rt_channel_is_closed(ch_h, ch_p) }, 1);

        for slot in [1usize, 2] {
            let (w, r) = unsafe { helper_await_global(worker, slot) };
            worker = w;
            assert_eq!(r.as_int(), Some(1));
        }

        for expected in [Some(10i64), Some(20), None] {
            let ch = unsafe { (&*worker).get_global(0) };
            let (w, st, v) = unsafe { helper_channel_recv(worker, ch, 0) };
            worker = w;
            if let Some(exp) = expected {
                assert_eq!(st, CHANNEL_WAIT_OK);
                assert_eq!(v.as_int(), Some(exp));
            } else {
                assert_eq!(st, CHANNEL_WAIT_CLOSED);
            }
        }

        unsafe { *out = Value::int(200) };
        worker
    }

    run_rust_class_test("Channel", &CH_CLS_ADDR, 4, root_body, 200);
}

#[test]
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
fn channel_timeouts_early_wake_and_closed_wins_over_timeout() {
    static CH_CLS_ADDR: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn delayed_sender(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _arg_count: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        worker = unsafe { helper_wait_waiters(worker, 0, false, 1) };
        let ch = unsafe { (&*worker).get_global(0) };
        let (w, st) = unsafe { helper_channel_send(worker, ch, Value::int(42), 0) };
        worker = w;
        assert_eq!(st, CHANNEL_WAIT_OK);
        unsafe { *out = Value::int(1) };
        worker
    }

    unsafe extern "C" fn root_body(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _arg_count: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let cls_raw = CH_CLS_ADDR.load(Ordering::Acquire) as *const u8;
        let ch = unsafe { helper_channel_new(worker, cls_raw, 1) };
        unsafe { (&mut *worker).set_global(0, ch) };

        let (w, st, _) =
            unsafe { helper_channel_recv(worker, ch, monotonic_now_ns() + 15_000_000) };
        worker = w;
        assert_eq!(st, CHANNEL_WAIT_TIMED_OUT);

        worker = unsafe { helper_spawn_global(worker, delayed_sender, 1) };
        let ch = unsafe { (&*worker).get_global(0) };
        let (w, st, val) =
            unsafe { helper_channel_recv(worker, ch, monotonic_now_ns() + 2_000_000_000) };
        worker = w;
        assert_eq!(st, CHANNEL_WAIT_OK);
        assert_eq!(val.as_int(), Some(42));
        let (w, _) = unsafe { helper_await_global(worker, 1) };
        worker = w;

        let ch = unsafe { (&*worker).get_global(0) };
        let (w, st) = unsafe { helper_channel_send(worker, ch, Value::int(1), 0) };
        worker = w;
        assert_eq!(st, CHANNEL_WAIT_OK);
        let ch = unsafe { (&*worker).get_global(0) };
        let (w, st) = unsafe {
            helper_channel_send(worker, ch, Value::int(2), monotonic_now_ns() + 15_000_000)
        };
        worker = w;
        assert_eq!(st, CHANNEL_WAIT_TIMED_OUT);

        let ch = unsafe { (&*worker).get_global(0) };
        let (ch_h, ch_p) = value_to_parts(ch);
        unsafe { baml_rt_channel_close(worker, ch_h, ch_p) };
        let (w, st) = unsafe { helper_channel_send(worker, ch, Value::int(3), 1) };
        worker = w;
        assert_eq!(st, CHANNEL_WAIT_CLOSED);

        unsafe { *out = Value::int(300) };
        worker
    }

    run_rust_class_test("Channel", &CH_CLS_ADDR, 4, root_body, 300);
}

#[test]
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
fn channel_cancellation_race_stress_zero_lost_items() {
    static CH_CLS_ADDR: AtomicUsize = AtomicUsize::new(0);
    const TOTAL_ITEMS: usize = 200;
    static RECEIVED_SEEN: [AtomicUsize; TOTAL_ITEMS + 1] =
        [const { AtomicUsize::new(0) }; TOTAL_ITEMS + 1];

    unsafe extern "C" fn cancellable_receiver(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _arg_count: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let ch = unsafe { (&*worker).get_global(0) };
        let (w, st, val) = unsafe { helper_channel_recv(worker, ch, 0) };
        worker = w;
        if unsafe { (&*worker).has_exception() } {
            unsafe { (&mut *worker).clear_exception() };
            unsafe { *out = Value::int(-1) };
            return worker;
        }
        if st == CHANNEL_WAIT_OK {
            let v = usize::try_from(val.as_int().unwrap()).unwrap();
            RECEIVED_SEEN[v].fetch_add(1, Ordering::Relaxed);
        }
        unsafe { *out = Value::int(1) };
        worker
    }

    unsafe extern "C" fn producer_task(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _arg_count: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        for i in 1..=TOTAL_ITEMS {
            let ch = unsafe { (&*worker).get_global(0) };
            let (w, st) = unsafe {
                helper_channel_send(worker, ch, Value::int(i64::try_from(i).unwrap()), 0)
            };
            worker = w;
            assert_eq!(st, CHANNEL_WAIT_OK);
            if i % 7 == 0 {
                worker = unsafe { task_yield(worker) };
            }
        }
        let (ch_h, ch_p) = value_to_parts(unsafe { (&*worker).get_global(0) });
        unsafe { baml_rt_channel_close(worker, ch_h, ch_p) };
        unsafe { *out = Value::int(i64::try_from(TOTAL_ITEMS).unwrap()) };
        worker
    }

    unsafe extern "C" fn root_body(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _arg_count: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let cls_raw = CH_CLS_ADDR.load(Ordering::Acquire) as *const u8;
        let ch = unsafe { helper_channel_new(worker, cls_raw, 4) };
        unsafe { (&mut *worker).set_global(0, ch) };
        for slot in &RECEIVED_SEEN {
            slot.store(0, Ordering::Release);
        }

        worker = unsafe { helper_spawn_global(worker, cancellable_receiver, 2) };
        worker = unsafe { helper_wait_waiters(worker, 0, false, 1) };
        let (fh, fp) = value_to_parts(unsafe { (&*worker).get_global(2) });
        assert_eq!(unsafe { baml_rt_future_cancel(worker, fh, fp) }, 1);
        let (w, cancel_res) = unsafe { helper_await_global(worker, 2) };
        worker = w;
        assert_eq!(cancel_res.as_int(), Some(-1));
        let ch = unsafe { (&*worker).get_global(0) };
        let (w, st) = unsafe { helper_channel_send(worker, ch, Value::int(9999), 0) };
        let (w, st2, got_sentinel) = unsafe { helper_channel_recv(w, (&*w).get_global(0), 0) };
        worker = w;
        assert_eq!(
            (st, st2, got_sentinel.as_int()),
            (CHANNEL_WAIT_OK, CHANNEL_WAIT_OK, Some(9999))
        );

        worker = unsafe { helper_spawn_global(worker, producer_task, 1) };

        for wave in 0..40 {
            worker = unsafe { helper_spawn_global(worker, cancellable_receiver, 2) };
            if wave % 2 == 0 {
                let (fh, fp) = value_to_parts(unsafe { (&*worker).get_global(2) });
                let _ = unsafe { baml_rt_future_cancel(worker, fh, fp) };
            }
            let (w, _) = unsafe { helper_await_global(worker, 2) };
            worker = w;
            if unsafe { (&*worker).has_exception() } {
                unsafe { (&mut *worker).clear_exception() };
            }
        }

        loop {
            let ch = unsafe { (&*worker).get_global(0) };
            let (w, st, val) = unsafe { helper_channel_recv(worker, ch, 0) };
            worker = w;
            if st == CHANNEL_WAIT_CLOSED {
                break;
            }
            assert_eq!(st, CHANNEL_WAIT_OK);
            let v = usize::try_from(val.as_int().unwrap()).unwrap();
            RECEIVED_SEEN[v].fetch_add(1, Ordering::Relaxed);
        }

        let (w, _) = unsafe { helper_await_global(worker, 1) };
        worker = w;

        let expected_sum = i64::try_from(TOTAL_ITEMS * (TOTAL_ITEMS + 1) / 2).unwrap();
        assert_eq!(RECEIVED_SEEN[0].load(Ordering::Acquire), 0);
        for (i, slot) in RECEIVED_SEEN.iter().enumerate().skip(1) {
            assert_eq!(
                slot.load(Ordering::Acquire),
                1,
                "item {i} must be received exactly once"
            );
        }

        unsafe { *out = Value::int(expected_sum) };
        worker
    }

    run_rust_class_test(
        "Channel",
        &CH_CLS_ADDR,
        4,
        root_body,
        i64::try_from(TOTAL_ITEMS * (TOTAL_ITEMS + 1) / 2).unwrap(),
    );
}

#[test]
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
fn channel_moving_gc_traces_buf_and_parked_waiter_slots_and_reclaims_unreachable() {
    static CH_CLS_ADDR: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn rendezvous_gc_sender(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _arg_count: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let s = unsafe {
            (&mut *worker).alloc_string_val("rendezvous-gc-payload-survives-minor-and-major-gc")
        };
        let ch = unsafe { (&*worker).get_global(1) };
        let (w, st) = unsafe { helper_channel_send(worker, ch, s, 0) };
        worker = w;
        assert_eq!(st, CHANNEL_WAIT_OK);
        unsafe { *out = Value::int(1) };
        worker
    }

    unsafe extern "C" fn root_body(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _arg_count: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let cls_raw = CH_CLS_ADDR.load(Ordering::Acquire) as *const u8;

        let ch = unsafe { helper_channel_new(worker, cls_raw, 8) };
        unsafe { (&mut *worker).set_global(0, ch) };

        for i in 0..8usize {
            let text = format!("buffered-nursery-item-{i}-with-long-heap-string-payload");
            let s = unsafe { (&mut *worker).alloc_string_val(&text) };
            let ch = unsafe { (&*worker).get_global(0) };
            let (w, st) = unsafe { helper_channel_send(worker, ch, s, 0) };
            worker = w;
            assert_eq!(st, CHANNEL_WAIT_OK);
        }

        let rch = unsafe { helper_channel_new(worker, cls_raw, 0) };
        unsafe { (&mut *worker).set_global(1, rch) };
        worker = unsafe { helper_spawn_global(worker, rendezvous_gc_sender, 2) };
        worker = unsafe { helper_wait_waiters(worker, 1, true, 1) };

        // 3. Create an unreachable channel with a Weak observer to verify Major GC collects it!
        //    Root `dead_ch` across `alloc_string_val` (which may trigger Minor GC under
        //    `BAML_GC_STRESS=1`), then drop the root after taking the `Weak` reference.
        let weak_dead = {
            let mark = unsafe { (&*worker).root_mark() };
            let dead_ch = unsafe { helper_channel_new(worker, cls_raw, 4) };
            let r_dead = unsafe { (&mut *worker).push_root(dead_ch) };
            let s = unsafe { (&mut *worker).alloc_string_val("garbage-string-in-dead-channel") };
            let dead_ch_live = unsafe { (&*worker).get_root(r_dead) };
            let (dh, dp) = value_to_parts(dead_ch_live);
            let (sh, sp) = value_to_parts(s);
            assert_eq!(
                unsafe { baml_rt_channel_try_send_fast(worker, dh, dp, sh, sp) },
                i64::from(CHANNEL_WAIT_OK)
            );
            let arc = extract_rust_handle_arc::<ChannelInner>(dead_ch_live).expect("ChannelInner");
            unsafe { (&mut *worker).pop_roots_to(mark) };
            Arc::downgrade(&arc)
        };

        unsafe {
            (&mut *worker).collect_minor(0);
            (&mut *worker).collect_minor(0);
            (&mut *worker).collect_major(0);
        }
        assert!(
            weak_dead.upgrade().is_none(),
            "unreachable Channel<T> must be collected by Major GC"
        );

        for i in 0..8usize {
            let ch = unsafe { (&*worker).get_global(0) };
            let (w, st, val) = unsafe { helper_channel_recv(worker, ch, 0) };
            worker = w;
            assert_eq!(st, CHANNEL_WAIT_OK);
            let expected = format!("buffered-nursery-item-{i}-with-long-heap-string-payload");
            assert_eq!(
                unsafe { bex2_heap::read_string_str(val) },
                Some(expected.as_str())
            );
        }

        let rch = unsafe { (&*worker).get_global(1) };
        let (w, st, rval) = unsafe { helper_channel_recv(worker, rch, 0) };
        worker = w;
        assert_eq!(st, CHANNEL_WAIT_OK);
        assert_eq!(
            unsafe { bex2_heap::read_string_str(rval) },
            Some("rendezvous-gc-payload-survives-minor-and-major-gc")
        );
        let (w, _) = unsafe { helper_await_global(worker, 2) };
        worker = w;

        unsafe { *out = Value::int(400) };
        worker
    }

    run_rust_class_test("Channel", &CH_CLS_ADDR, 4, root_body, 400);
}

#[test]
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
fn task_id_monotonic_stable_across_yield_and_never_reused_across_slab_recycling() {
    use std::collections::HashSet;

    static TID_CLS_ADDR: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn child_get_task_id(
        worker: *mut OSWorker,
        _args: *const Value,
        _arg_count: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let cls_raw = TID_CLS_ADDR.load(Ordering::Acquire) as *const u8;
        let mut id_val = Value::NULL;
        unsafe { baml_rt_task_id_current(worker, cls_raw, &raw mut id_val) };
        let raw_id = extract_rust_handle_arc::<TaskIdInner>(id_val)
            .expect("TaskIdInner")
            .0;
        unsafe { *out = Value::int(raw_id.cast_signed()) };
        worker
    }

    unsafe extern "C" fn root_body(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _arg_count: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let cls_raw = TID_CLS_ADDR.load(Ordering::Acquire) as *const u8;

        let mut id1 = Value::NULL;
        unsafe { baml_rt_task_id_current(worker, cls_raw, &raw mut id1) };
        unsafe { (&mut *worker).set_global(0, id1) };

        worker = unsafe { task_yield(worker) };
        worker = unsafe { task_sleep_ns(worker, 2_000_000, false) };

        let mark = unsafe { (&*worker).root_mark() };
        let mut id2 = Value::NULL;
        unsafe { baml_rt_task_id_current(worker, cls_raw, &raw mut id2) };
        let r_id2 = unsafe { (&mut *worker).push_root(id2) };
        let (h1, p1) = value_to_parts(unsafe { (&*worker).get_global(0) });
        let (h2, p2) = value_to_parts(unsafe { (&*worker).get_root(r_id2) });
        assert_eq!(unsafe { baml_rt_task_id_eq(h1, p1, h2, p2) }, 1);

        let mut hash1 = Value::NULL;
        let (h1, p1) = value_to_parts(unsafe { (&*worker).get_global(0) });
        unsafe { baml_rt_task_id_hash(worker, h1, p1, &raw mut hash1) };
        let r_hash1 = unsafe { (&mut *worker).push_root(hash1) };

        let mut hash2 = Value::NULL;
        let (h2, p2) = value_to_parts(unsafe { (&*worker).get_root(r_id2) });
        unsafe { baml_rt_task_id_hash(worker, h2, p2, &raw mut hash2) };
        let r_hash2 = unsafe { (&mut *worker).push_root(hash2) };

        let read_bytes_vec = |val: Value| -> Option<Vec<u8>> {
            if unsafe { bex2_abi::value_layout(val) } != Some(bex2_heap_types::ObjectLayout::Bytes)
            {
                return None;
            }
            let bytes = unsafe {
                val.as_ptr()?
                    .cast::<bex2_heap_types::BytesObject>()
                    .as_ref()
            };
            Some(
                bytes
                    .as_atomic_slice()
                    .iter()
                    .map(|b| b.load(Ordering::Relaxed))
                    .collect(),
            )
        };
        let b1 = read_bytes_vec(unsafe { (&*worker).get_root(r_hash1) }).expect("hash1 Bytes");
        let b2 = read_bytes_vec(unsafe { (&*worker).get_root(r_hash2) }).expect("hash2 Bytes");
        assert!(!b1.is_empty());
        assert_eq!(b1, b2);

        let mut str_val = Value::NULL;
        let (h1, p1) = value_to_parts(unsafe { (&*worker).get_global(0) });
        unsafe { baml_rt_task_id_to_string(worker, h1, p1, &raw mut str_val) };
        let s = unsafe { bex2_heap::read_string_str(str_val) }.expect("TaskId to_string");
        assert!(s.starts_with("TaskId(") && s.ends_with(')'), "got {s}");

        let root_raw = extract_rust_handle_arc::<TaskIdInner>(unsafe { (&*worker).get_global(0) })
            .expect("TaskIdInner")
            .0;
        unsafe { (&mut *worker).pop_roots_to(mark) };

        let mut seen = HashSet::from([root_raw]);
        for _ in 0..1500 {
            let clo = alloc_rust_task_closure(unsafe { &mut *worker }, child_get_task_id, &[]);
            let (w, fut) = unsafe { task_spawn_simple(worker, clo) };
            let (w, res) = unsafe { task_await_future(w, fut, false) };
            worker = w;
            let cid = res.as_int().expect("child task id").cast_unsigned();
            assert!(
                seen.insert(cid),
                "TaskId {cid} was reused across slab recycling!"
            );
        }
        assert_eq!(seen.len(), 1501);

        unsafe { *out = Value::int(1501) };
        worker
    }

    run_rust_class_test("TaskId", &TID_CLS_ADDR, 2, root_body, 1501);
}

#[test]
fn standalone_worker_promoted_channel_remembers_nursery_refs_across_minor_gc() {
    let cls_box = TestClassBox::new("Channel", 0, ClassKind::RUST);
    let cls_raw = cls_box.ptr.as_ptr().cast_const();
    let mut worker = OSWorker::new_standalone(1, StackMaps::empty(), ptr::null());
    let w_ptr = ptr::from_mut::<OSWorker>(worker.as_mut());

    let (ty_h, ty_p) = value_to_parts(Value::NULL);
    let mut ch = Value::NULL;
    unsafe { baml_rt_channel_new(w_ptr, cls_raw, 4, ty_h, ty_p, &raw mut ch) };
    worker.set_global(0, ch);

    worker.collect_minor(0);
    worker.collect_minor(0);
    let ch_addr = worker
        .get_global(0)
        .as_ptr()
        .expect("channel ptr")
        .addr()
        .as_ptr() as usize;
    assert!(
        !worker.heap().in_nursery(ch_addr),
        "expected channel wrapper to be promoted to Old-Gen"
    );

    let payload = "standalone-worker-old-channel-nursery-string-survives-minor-gc";
    let s = worker.alloc_string_val(payload);
    let (ch_h, ch_p) = value_to_parts(worker.get_global(0));
    let (s_h, s_p) = value_to_parts(s);
    assert_eq!(
        unsafe { baml_rt_channel_try_send_fast(w_ptr, ch_h, ch_p, s_h, s_p) },
        i64::from(CHANNEL_WAIT_OK)
    );

    let major_before = worker.heap().major_collections();
    worker.collect_minor(0);
    worker.collect_minor(0);
    assert_eq!(
        worker.heap().major_collections(),
        major_before,
        "expected minor collections without major GC escalation"
    );

    let (ch_h, ch_p) = value_to_parts(worker.get_global(0));
    let mut got = Value::NULL;
    assert_eq!(
        unsafe { baml_rt_channel_try_recv_fast(w_ptr, ch_h, ch_p, &raw mut got) },
        i64::from(CHANNEL_WAIT_OK)
    );
    assert_eq!(unsafe { bex2_heap::read_string_str(got) }, Some(payload));
}

#[test]
fn direct_invocation_task_id_is_stable_and_unique_across_invocations_and_schedulers() {
    let cls_box = TestClassBox::new("TaskId", 0, ClassKind::RUST);
    let cls_raw = cls_box.ptr.as_ptr().cast_const();
    let rt = Runtime::new(2, StackMaps::empty(), ptr::null());
    let mut worker = OSWorker::new(Arc::clone(&rt));
    let w_ptr = ptr::from_mut::<OSWorker>(worker.as_mut());

    let sched1 = Scheduler::with_worker_count(Arc::clone(&rt), 1);
    let mark = worker.root_mark();
    let (mut a, mut b) = (Value::NULL, Value::NULL);
    unsafe { baml_rt_task_id_current(w_ptr, cls_raw, &raw mut a) };
    let ra = worker.push_root(a);
    unsafe { baml_rt_task_id_current(w_ptr, cls_raw, &raw mut b) };
    let rb = worker.push_root(b);
    let (ah, ap) = value_to_parts(worker.get_root(ra));
    let (bh, bp) = value_to_parts(worker.get_root(rb));
    assert_eq!(unsafe { baml_rt_task_id_eq(ah, ap, bh, bp) }, 1);
    let id_first = extract_rust_handle_arc::<TaskIdInner>(worker.get_root(ra))
        .expect("TaskIdInner")
        .0;

    assert_eq!(worker.replace_direct_task_id(0), id_first);
    let mut c = Value::NULL;
    unsafe { baml_rt_task_id_current(w_ptr, cls_raw, &raw mut c) };
    let id_second = extract_rust_handle_arc::<TaskIdInner>(c)
        .expect("TaskIdInner")
        .0;
    assert!(id_second > id_first);
    worker.pop_roots_to(mark);
    sched1.shutdown_background_workers(&mut worker);
    drop(sched1);

    let sched2 = Scheduler::with_worker_count(Arc::clone(&rt), 1);
    worker.replace_direct_task_id(0);
    let mut d = Value::NULL;
    unsafe { baml_rt_task_id_current(w_ptr, cls_raw, &raw mut d) };
    let id_third = extract_rust_handle_arc::<TaskIdInner>(d)
        .expect("TaskIdInner")
        .0;
    assert!(id_third > id_second);
    sched2.shutdown_background_workers(&mut worker);
}

#[test]
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
fn channel_deadlines_at_commit_closed_finality_and_middle_waiter_fifo() {
    static CH_CLS_ADDR: AtomicUsize = AtomicUsize::new(0);
    static NEXT_ITEM: AtomicI64 = AtomicI64::new(0);

    unsafe extern "C" fn sender_with_item(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _arg_count: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let item = Value::int(NEXT_ITEM.load(Ordering::Acquire));
        let ch = unsafe { (&*worker).get_global(0) };
        let (w, st) = unsafe { helper_channel_send(worker, ch, item, 0) };
        worker = w;
        if unsafe { (&*worker).has_exception() } {
            unsafe { (&mut *worker).clear_exception() };
            unsafe { *out = Value::int(-1) };
            return worker;
        }
        unsafe { *out = Value::int(i64::from(st)) };
        worker
    }

    unsafe extern "C" fn root_body(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _arg_count: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let cls_raw = CH_CLS_ADDR.load(Ordering::Acquire) as *const u8;

        let ch = unsafe { helper_channel_new(worker, cls_raw, 1) };
        unsafe { (&mut *worker).set_global(0, ch) };
        let (w, st) = unsafe { helper_channel_send(worker, ch, Value::int(100), 0) };
        worker = w;
        assert_eq!(st, CHANNEL_WAIT_OK);

        for (idx, val) in [(1usize, 1i64), (2, 2), (3, 3)] {
            NEXT_ITEM.store(val, Ordering::Release);
            worker = unsafe { helper_spawn_global(worker, sender_with_item, idx) };
            worker = unsafe { helper_wait_waiters(worker, 0, true, idx) };
        }

        let (fh2, fp2) = value_to_parts(unsafe { (&*worker).get_global(2) });
        let _ = unsafe { baml_rt_future_cancel(worker, fh2, fp2) };
        let (w, _) = unsafe { helper_await_global(worker, 2) };
        worker = w;
        if unsafe { (&*worker).has_exception() } {
            unsafe { (&mut *worker).clear_exception() };
        }
        let ch_arc = extract_rust_handle_arc::<ChannelInner>(unsafe { (&*worker).get_global(0) })
            .expect("ChannelInner");
        assert_eq!(ch_arc.parked_waiter_count(true), 2);

        let mut got = Vec::new();
        for _ in 0..3 {
            let ch = unsafe { (&*worker).get_global(0) };
            let (w, st, v) = unsafe { helper_channel_recv(worker, ch, 0) };
            worker = w;
            assert_eq!(st, CHANNEL_WAIT_OK);
            got.push(v.as_int().unwrap());
        }
        assert_eq!(got, vec![100, 1, 3]);

        for idx in [1usize, 3] {
            let (w, r) = unsafe { helper_await_global(worker, idx) };
            worker = w;
            assert_eq!(r.as_int(), Some(i64::from(CHANNEL_WAIT_OK)));
        }

        let (ch_h, ch_p) = value_to_parts(unsafe { (&*worker).get_global(0) });
        unsafe { baml_rt_channel_close(worker, ch_h, ch_p) };
        for _ in 0..2 {
            let ch = unsafe { (&*worker).get_global(0) };
            let (w, st, _) = unsafe { helper_channel_recv(worker, ch, 0) };
            worker = w;
            assert_eq!(st, CHANNEL_WAIT_CLOSED);
        }

        unsafe { *out = Value::int(500) };
        worker
    }

    run_rust_class_test("Channel", &CH_CLS_ADDR, 4, root_body, 500);
}

#[test]
fn unreachable_nursery_channel_does_not_resurrect_buffered_payload_on_minor_gc() {
    struct DropCounter(Arc<AtomicUsize>);
    impl Drop for DropCounter {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::Release);
        }
    }

    let cls_box = TestClassBox::new("Channel", 0, ClassKind::RUST);
    let cls_raw = cls_box.ptr.as_ptr().cast_const();
    let mut worker = OSWorker::new_standalone(2, StackMaps::empty(), ptr::null());
    let w_ptr = ptr::from_mut::<OSWorker>(worker.as_mut());

    let drops = Arc::new(AtomicUsize::new(0));
    {
        let mark = worker.root_mark();
        let (ty_h, ty_p) = value_to_parts(Value::NULL);
        let mut ch = Value::NULL;
        unsafe { baml_rt_channel_new(w_ptr, cls_raw, 4, ty_h, ty_p, &raw mut ch) };
        let r_ch = worker.push_root(ch);
        let guard = worker.alloc_rust_handle(None, DropCounter(Arc::clone(&drops)));
        let (ch_h, ch_p) = value_to_parts(worker.get_root(r_ch));
        let (g_h, g_p) = value_to_parts(guard);
        assert_eq!(
            unsafe { baml_rt_channel_try_send_fast(w_ptr, ch_h, ch_p, g_h, g_p) },
            i64::from(CHANNEL_WAIT_OK)
        );
        worker.pop_roots_to(mark);
    }
    worker.collect_minor(0);
    assert_eq!(
        drops.load(Ordering::Acquire),
        1,
        "unreachable Nursery Channel<T> resurrected its buffered Nursery payload on Minor GC"
    );

    let (ty_h, ty_p) = value_to_parts(Value::NULL);
    let mut ch = Value::NULL;
    unsafe { baml_rt_channel_new(w_ptr, cls_raw, 4, ty_h, ty_p, &raw mut ch) };
    worker.set_global(0, ch);
    worker.collect_major(0);
    let ch_addr = worker
        .get_global(0)
        .as_ptr()
        .expect("channel ptr")
        .addr()
        .as_ptr() as usize;
    assert!(!worker.heap().in_nursery(ch_addr));

    let msg = "post-major-gc-nursery-string-survives-minor-gc";
    let s = worker.alloc_string_val(msg);
    let (ch_h, ch_p) = value_to_parts(worker.get_global(0));
    let (s_h, s_p) = value_to_parts(s);
    assert_eq!(
        unsafe { baml_rt_channel_try_send_fast(w_ptr, ch_h, ch_p, s_h, s_p) },
        i64::from(CHANNEL_WAIT_OK)
    );
    let major_before = worker.heap().major_collections();
    worker.collect_minor(0);
    worker.collect_minor(0);
    assert_eq!(worker.heap().major_collections(), major_before);

    let (ch_h, ch_p) = value_to_parts(worker.get_global(0));
    let mut got = Value::NULL;
    assert_eq!(
        unsafe { baml_rt_channel_try_recv_fast(w_ptr, ch_h, ch_p, &raw mut got) },
        i64::from(CHANNEL_WAIT_OK)
    );
    assert_eq!(unsafe { bex2_heap::read_string_str(got) }, Some(msg));
}

#[test]
fn huge_finite_channel_timeout_does_not_collide_with_infinite_sentinel() {
    let rt = Runtime::new(0, StackMaps::empty(), ptr::null());
    let mut worker = OSWorker::new(Arc::clone(&rt));

    let (nh, np) = value_to_parts(Value::NULL);
    assert_eq!(unsafe { baml_rt_channel_deadline_ns(nh, np) }, u64::MAX);

    let (zh, zp) = value_to_parts(Value::int(0));
    assert_eq!(unsafe { baml_rt_channel_deadline_ns(zh, zp) }, 0);

    for raw in [i128::from(u64::MAX), i128::from(u64::MAX) + 10] {
        let big = worker.alloc_bigint_i128_val(raw);
        let (bh, bp) = value_to_parts(big);
        let dl = unsafe { baml_rt_channel_deadline_ns(bh, bp) };
        assert!(
            dl > 0 && dl < u64::MAX,
            "huge finite timeout {raw} must stay finite (< u64::MAX), got {dl}"
        );
    }
}

#[test]
fn wake_all_idle_wakes_each_worker_once() {
    const WORKERS: usize = 8;
    const CALLS: usize = 500;

    struct NoWork;
    impl ParkHost for NoWork {
        fn is_stopping(&self) -> bool {
            false
        }
        fn has_work(&self) -> bool {
            false
        }
        fn has_io_poller(&self) -> bool {
            false
        }
        fn needs_poller(&self) -> bool {
            false
        }
        fn poll(&self) {}
        fn kick_poller(&self) {}
    }

    let park_state = SchedulerParkState::new(WORKERS);
    let done = AtomicBool::new(false);
    let pushed = AtomicUsize::new(0);

    std::thread::scope(|scope| {
        for slot in 0..WORKERS {
            let (park_state, done, pushed) = (&park_state, &done, &pushed);
            scope.spawn(move || {
                while !done.load(Ordering::SeqCst) {
                    park_state.push_idle(slot);
                    pushed.fetch_add(1, Ordering::SeqCst);
                    if done.load(Ordering::SeqCst) {
                        park_state.wake_all_idle(&NoWork);
                    }
                    park_state.wait_until_popped(slot);
                    park_state.stop_searching();
                }
            });
        }
        let mut most = 0;
        for call in 1..=CALLS {
            while pushed.load(Ordering::SeqCst) < call * WORKERS {
                thread::yield_now();
            }
            park_state.wake_all_idle(&NoWork);
            most = most.max(pushed.load(Ordering::SeqCst).saturating_sub(call * WORKERS));
            if most > WORKERS {
                break;
            }
        }
        done.store(true, Ordering::SeqCst);
        park_state.wake_all_idle(&NoWork);
        assert!(
            most <= WORKERS,
            "one call woke {WORKERS} workers at least {most} times"
        );
    });
    let state = park_state.load(Ordering::SeqCst);
    assert_eq!((state.idle_head, state.num_searching), (IDLE_EMPTY, 0));
}

#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
#[test]
fn one_task_at_a_time_never_overlaps_tasks() {
    static RUNNING: AtomicUsize = AtomicUsize::new(0);
    static OVERLAPS: AtomicUsize = AtomicUsize::new(0);
    static TURNS: AtomicUsize = AtomicUsize::new(0);
    static SCHED: std::sync::OnceLock<std::sync::Weak<Scheduler>> = std::sync::OnceLock::new();

    unsafe extern "C" fn child(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        _out: *mut Value,
    ) -> *mut OSWorker {
        for _ in 0..20 {
            if RUNNING.fetch_add(1, Ordering::SeqCst) != 0 {
                OVERLAPS.fetch_add(1, Ordering::SeqCst);
            }
            thread::sleep(Duration::from_micros(200));
            RUNNING.fetch_sub(1, Ordering::SeqCst);
            TURNS.fetch_add(1, Ordering::SeqCst);
            worker = unsafe { task_yield(worker) };
        }
        worker
    }
    unsafe extern "C" fn root(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        for slot in 0..4 {
            worker = unsafe { helper_spawn_global(worker, child, slot) };
        }
        let sched = SCHED.get().and_then(std::sync::Weak::upgrade).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !sched.has_task_waiting_for_turn() && std::time::Instant::now() < deadline {
            thread::yield_now();
        }
        let waiting = sched.has_task_waiting_for_turn();
        drop(sched);
        unsafe { (&mut *worker).collect(0) };
        for slot in 0..4 {
            (worker, _) = unsafe { helper_await_global(worker, slot) };
        }
        unsafe { *out = Value::int(i64::from(waiting)) };
        worker
    }

    let rt = Runtime::new(4, StackMaps::empty(), ptr::null());
    let mut worker = OSWorker::new(Arc::clone(&rt));
    let sched = Scheduler::one_task_at_a_time_with_worker_count(Arc::clone(&rt), 4);
    SCHED.set(Arc::downgrade(&sched)).unwrap();
    let res = unsafe { sched.run_rust_root_task(&mut worker, root, ptr::null(), 0) };
    sched.detach();
    assert_eq!(
        res.as_int(),
        Some(1),
        "no task waited during the collection"
    );
    assert_eq!(TURNS.load(Ordering::SeqCst), 80);
    assert_eq!(OVERLAPS.load(Ordering::SeqCst), 0);
}

#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
#[test]
fn one_task_at_a_time_preempts_for_a_waiting_task() {
    static STARTED: AtomicBool = AtomicBool::new(false);
    static OTHER_RAN: AtomicBool = AtomicBool::new(false);
    static SCHED: std::sync::OnceLock<std::sync::Weak<Scheduler>> = std::sync::OnceLock::new();

    unsafe extern "C" fn spinner(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        STARTED.store(true, Ordering::SeqCst);
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let sched = SCHED.get().and_then(std::sync::Weak::upgrade).unwrap();
        while !sched.has_task_waiting_for_turn() && std::time::Instant::now() < deadline {
            thread::yield_now();
        }
        drop(sched);
        while !OTHER_RAN.load(Ordering::SeqCst) && std::time::Instant::now() < deadline {
            if unsafe { (*worker).stack_limit().load(Ordering::SeqCst) } == usize::MAX {
                worker = unsafe { task_yield(worker) };
            }
            std::hint::spin_loop();
        }
        unsafe { *out = Value::int(i64::from(OTHER_RAN.load(Ordering::SeqCst))) };
        worker
    }
    unsafe extern "C" fn other(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        _out: *mut Value,
    ) -> *mut OSWorker {
        while !STARTED.load(Ordering::SeqCst) {
            worker = unsafe { task_yield(worker) };
        }
        OTHER_RAN.store(true, Ordering::SeqCst);
        worker
    }
    unsafe extern "C" fn root(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        worker = unsafe { helper_spawn_global(worker, spinner, 0) };
        worker = unsafe { helper_spawn_global(worker, other, 1) };
        let spun;
        (worker, spun) = unsafe { helper_await_global(worker, 0) };
        (worker, _) = unsafe { helper_await_global(worker, 1) };
        unsafe { *out = spun };
        worker
    }

    let rt = Runtime::new(4, StackMaps::empty(), ptr::null());
    let mut worker = OSWorker::new(Arc::clone(&rt));
    let sched = Scheduler::one_task_at_a_time_with_worker_count(Arc::clone(&rt), 4);
    SCHED.set(Arc::downgrade(&sched)).unwrap();
    let res = unsafe { sched.run_rust_root_task(&mut worker, root, ptr::null(), 0) };
    sched.detach();
    assert_eq!(res.as_int(), Some(1), "the other task never got a turn");
}

#[test]
fn spawn_closure_direct_host_closure_populates_future_ty_without_runtime_hook() {
    use bex2_abi::{TAG_OBJ_FUNCTION, value_as_raw_ptr};
    use bex2_heap_types::{CalleeLayout, EntryPoint, FutureObject, Object, ThinArc};

    unsafe extern "C" fn host_trampoline(
        _w: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
        _tas: *const Value,
        _ntas: usize,
    ) {
        if !out.is_null() {
            unsafe { *out = Value::int(7) };
        }
    }

    let rt = Runtime::new(0, StackMaps::empty(), ptr::null());
    let sched = Scheduler::with_worker_count(Arc::clone(&rt), 1);
    let mut worker = OSWorker::new(Arc::clone(&rt));

    let entry = unsafe {
        EntryPoint::from_ptr(NonNull::new(host_trampoline as *const () as *mut u8).unwrap())
    };
    let int_ty = worker.sentinels().int_type;
    let str_ty = worker.sentinels().string_type;
    let hc_val = unsafe {
        let hc = worker.alloc_host_closure(
            CalleeLayout::EMPTY,
            entry,
            ThinArc::new(()),
            int_ty,
            str_ty,
            &[],
        );
        Value::object(TAG_OBJ_FUNCTION, hc.cast::<Object>())
    };

    let fut_val = unsafe { sched.spawn_closure_direct(&mut worker, hc_val, Value::NULL) };
    let fut_ptr = value_as_raw_ptr(fut_val).cast::<FutureObject>();
    let ty_ptr = unsafe { (*fut_ptr).ty }.expect("HostClosure spawn must populate FutureObject.ty");
    let ty_ref = unsafe { ty_ptr.as_ref() };
    let ty_str = format!("{:?}", ty_ref.ty);
    assert!(
        ty_str.contains("Future(Int, String)"),
        "expected Future(Int, String), got {ty_str}"
    );
    sched.detach();
}

// ----------------------------------------------------------------------------
// Dispatch fairness, timers and shutdown
// ----------------------------------------------------------------------------

/// Runs `root` on a fresh `workers`-worker scheduler and returns its int result.
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
fn run_int_root(
    workers: usize,
    globals: usize,
    root: unsafe extern "C" fn(*mut OSWorker, *const Value, usize, *mut Value) -> *mut OSWorker,
) -> i64 {
    let rt = Runtime::new(globals, StackMaps::empty(), ptr::null());
    let mut worker = OSWorker::new(Arc::clone(&rt));
    let sched = Scheduler::with_worker_count(Arc::clone(&rt), workers);
    let result = unsafe { sched.run_rust_root_task(&mut worker, root, ptr::null(), 0) };
    assert!(!worker.has_exception());
    sched.detach();
    result.as_int().unwrap()
}

/// Two tasks that wake each other through channels must let a third, already
/// queued task run on a one-worker scheduler.
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
#[test]
fn handoff_pair_does_not_starve_a_queued_task() {
    static CLS: AtomicUsize = AtomicUsize::new(0);
    static VICTIM_RAN: AtomicBool = AtomicBool::new(false);
    static HANDOFFS: AtomicUsize = AtomicUsize::new(0);
    const MAX_HANDOFFS: usize = 100_000;

    unsafe fn ping_pong(mut w: *mut OSWorker, tx: usize, rx: usize) -> *mut OSWorker {
        while !VICTIM_RAN.load(Ordering::SeqCst) && HANDOFFS.load(Ordering::SeqCst) < MAX_HANDOFFS {
            let ch = unsafe { (&*w).get_global(tx) };
            (w, _) = unsafe { helper_channel_send(w, ch, Value::int(1), 0) };
            let ch = unsafe { (&*w).get_global(rx) };
            (w, _, _) = unsafe { helper_channel_recv(w, ch, 0) };
            HANDOFFS.fetch_add(1, Ordering::SeqCst);
        }
        // Release the partner, which may still wait for one more message.
        let ch = unsafe { (&*w).get_global(tx) };
        unsafe { helper_channel_send(w, ch, Value::int(1), monotonic_now_ns() + 1) }.0
    }
    unsafe extern "C" fn ping(
        w: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        _out: *mut Value,
    ) -> *mut OSWorker {
        unsafe { ping_pong(w, 0, 1) }
    }
    unsafe extern "C" fn pong(
        w: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        _out: *mut Value,
    ) -> *mut OSWorker {
        unsafe { ping_pong(w, 1, 0) }
    }
    unsafe extern "C" fn victim(
        w: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        _out: *mut Value,
    ) -> *mut OSWorker {
        VICTIM_RAN.store(true, Ordering::SeqCst);
        w
    }
    unsafe extern "C" fn root(
        mut w: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        for slot in 0..2 {
            let ch = unsafe { helper_channel_new(w, CLS.load(Ordering::Acquire) as *const u8, 1) };
            unsafe { (&mut *w).set_global(slot, ch) };
        }
        w = unsafe { helper_spawn_global(w, ping, 3) };
        w = unsafe { helper_spawn_global(w, victim, 2) };
        w = unsafe { helper_spawn_global(w, pong, 4) };
        (w, _) = unsafe { helper_await_global(w, 2) };
        unsafe { *out = Value::int(i64::try_from(HANDOFFS.load(Ordering::SeqCst)).unwrap()) };
        w
    }

    let cls = TestClassBox::new("Channel", 0, ClassKind::RUST);
    CLS.store(cls.as_raw() as usize, Ordering::Release);
    let handoffs = run_int_root(1, 8, root);
    assert!(
        handoffs < 100,
        "the queued task waited for {handoffs} handoffs"
    );
}

/// A native future that wakes itself on every poll must let a native future
/// queued on the same worker run.
#[test]
fn self_waking_native_future_does_not_starve_a_queued_one() {
    use std::{
        future::Future,
        pin::Pin,
        task::{Context, Poll},
    };

    const MAX_POLLS: usize = 100_000;

    struct SelfWaker {
        sched: std::sync::Weak<Scheduler>,
        polls: usize,
        victim_ran: Arc<AtomicBool>,
        done: std::sync::mpsc::Sender<usize>,
    }
    impl Future for SelfWaker {
        type Output = ();
        fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
            if self.polls == 0 {
                let ran = Arc::clone(&self.victim_ran);
                let sched = self.sched.upgrade().unwrap();
                drop(sched.spawn_native_future(async move { ran.store(true, Ordering::SeqCst) }));
            }
            self.polls += 1;
            if self.victim_ran.load(Ordering::SeqCst) || self.polls == MAX_POLLS {
                self.done.send(self.polls).unwrap();
                return Poll::Ready(());
            }
            cx.waker().wake_by_ref();
            Poll::Pending
        }
    }

    let rt = Runtime::new(0, StackMaps::empty(), ptr::null());
    let sched = Scheduler::with_worker_count(Arc::clone(&rt), 1);
    let (done, polls) = std::sync::mpsc::channel();
    drop(sched.spawn_native_future(SelfWaker {
        sched: Arc::downgrade(&sched),
        polls: 0,
        victim_ran: Arc::new(AtomicBool::new(false)),
        done,
    }));
    let serving = Arc::clone(&sched);
    let server = thread::spawn(move || {
        let mut worker = OSWorker::new(rt);
        serving.serve(&mut worker);
    });
    let polls = polls.recv_timeout(Duration::from_secs(10)).unwrap();
    sched.request_shutdown();
    server.join().unwrap();
    assert!(polls < 100, "the queued future waited for {polls} polls");
}

/// The root task starts before the preemption monitor does. Its first run must
/// still be preempted for the task it spawned.
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
#[test]
fn first_run_of_the_root_task_is_preempted() {
    static CHILD_RAN: AtomicBool = AtomicBool::new(false);

    unsafe extern "C" fn child(
        w: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        _out: *mut Value,
    ) -> *mut OSWorker {
        CHILD_RAN.store(true, Ordering::SeqCst);
        w
    }
    unsafe extern "C" fn root(
        mut w: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        w = unsafe { helper_spawn_global(w, child, 0) };
        let deadline = Instant::now() + Duration::from_secs(3);
        while !CHILD_RAN.load(Ordering::SeqCst) && Instant::now() < deadline {
            // The check compiled code makes on every loop iteration.
            if unsafe { (*w).stack_limit().load(Ordering::SeqCst) } == usize::MAX {
                w = unsafe { task_yield(w) };
            }
            std::hint::spin_loop();
        }
        unsafe { *out = Value::int(i64::from(CHILD_RAN.load(Ordering::SeqCst))) };
        w
    }

    assert_eq!(run_int_root(1, 1, root), 1, "the root was never preempted");
}

/// A worker that fires a timer armed on another worker runs the task it woke
/// before any work it steals.
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
#[test]
fn task_woken_by_a_stolen_timer_runs_before_stolen_work() {
    static BLOCKER_STARTED: AtomicBool = AtomicBool::new(false);
    static RELEASE_BLOCKER: AtomicBool = AtomicBool::new(false);
    static SLEEPER_WOKE: AtomicBool = AtomicBool::new(false);
    static RAN_FIRST: AtomicUsize = AtomicUsize::new(0);

    fn wait_for(flag: &AtomicBool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !flag.load(Ordering::SeqCst) {
            assert!(Instant::now() < deadline, "timed out");
            thread::yield_now();
        }
    }
    unsafe extern "C" fn blocker(
        w: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        _out: *mut Value,
    ) -> *mut OSWorker {
        BLOCKER_STARTED.store(true, Ordering::SeqCst);
        wait_for(&RELEASE_BLOCKER);
        w
    }
    unsafe extern "C" fn sleeper(
        mut w: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        _out: *mut Value,
    ) -> *mut OSWorker {
        w = unsafe { task_sleep_ns(w, 5_000_000, false) };
        SLEEPER_WOKE.store(true, Ordering::SeqCst);
        w
    }
    unsafe extern "C" fn stealable(
        w: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        _out: *mut Value,
    ) -> *mut OSWorker {
        if !SLEEPER_WOKE.load(Ordering::SeqCst) {
            RAN_FIRST.fetch_add(1, Ordering::SeqCst);
        }
        w
    }
    unsafe extern "C" fn root(
        mut w: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        // Occupy the other worker, then let the sleeper arm its timer on this one.
        w = unsafe { helper_spawn_global(w, blocker, 0) };
        wait_for(&BLOCKER_STARTED);
        w = unsafe { helper_spawn_global(w, sleeper, 1) };
        w = unsafe { task_yield(w) };
        w = unsafe { helper_spawn_global(w, stealable, 2) };
        w = unsafe { helper_spawn_global(w, stealable, 3) };
        // The timer expires while this worker is busy. The other one then finds
        // both the timer and the queued tasks here.
        thread::sleep(Duration::from_millis(20));
        RELEASE_BLOCKER.store(true, Ordering::SeqCst);
        wait_for(&SLEEPER_WOKE);
        for slot in 0..4 {
            (w, _) = unsafe { helper_await_global(w, slot) };
        }
        unsafe { *out = Value::int(i64::try_from(RAN_FIRST.load(Ordering::SeqCst)).unwrap()) };
        w
    }

    assert_eq!(
        run_int_root(2, 4, root),
        0,
        "stolen tasks ran before the task whose timer had expired"
    );
}

/// The preemption monitor sleeps while all tasks wait, and is back in time to interrupt a
/// task that then keeps the only worker busy.
#[cfg(all(
    target_os = "linux",
    any(target_arch = "aarch64", target_arch = "x86_64")
))]
#[test]
fn preemption_monitor_sleeps_while_nothing_runs() {
    static OTHER_RAN: AtomicBool = AtomicBool::new(false);

    /// How often the monitor thread of this process has gone to sleep.
    fn monitor_waits() -> Option<i64> {
        let threads = std::fs::read_dir("/proc/self/task").unwrap();
        let status = threads
            .filter_map(|t| std::fs::read_to_string(t.unwrap().path().join("status")).ok())
            .find(|status| status.starts_with("Name:\tbex2-preempt"))?;
        let line = status
            .lines()
            .find(|l| l.starts_with("voluntary_ctxt_switches"))?;
        line.split_whitespace().last()?.parse().ok()
    }
    unsafe extern "C" fn other(
        w: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        _out: *mut Value,
    ) -> *mut OSWorker {
        OTHER_RAN.store(true, Ordering::SeqCst);
        w
    }
    unsafe extern "C" fn root(
        mut w: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        w = unsafe { helper_spawn_global(w, other, 0) };
        (w, _) = unsafe { helper_await_global(w, 0) };
        OTHER_RAN.store(false, Ordering::SeqCst);

        // A thread gets its name only once it runs, which takes a while on a busy machine.
        let start = Instant::now();
        let before = loop {
            if let Some(waits) = monitor_waits() {
                break waits;
            }
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "no monitor thread"
            );
            std::thread::yield_now();
        };
        w = unsafe { task_sleep_ns(w, 500_000_000, false) };
        let waits = monitor_waits().unwrap() - before;

        w = unsafe { helper_spawn_global(w, other, 1) };
        let start = Instant::now();
        while !OTHER_RAN.load(Ordering::SeqCst) && start.elapsed() < Duration::from_secs(5) {
            if unsafe { (*w).stack_limit().load(Ordering::SeqCst) } == usize::MAX {
                w = unsafe { task_yield(w) };
            }
            std::hint::spin_loop();
        }
        assert!(
            OTHER_RAN.load(Ordering::SeqCst),
            "the running task was never interrupted"
        );
        unsafe { *out = Value::int(waits) };
        w
    }

    let waits = run_int_root(1, 2, root);
    assert!(waits < 20, "the monitor woke up {waits} times in 500 ms");
}

/// While a timer is armed, a task that waits forever is no deadlock. Once the timer has
/// fired, it is one, although nothing has run since: the monitor has to look again.
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
#[test]
fn deadlock_is_found_when_the_last_timer_fires() {
    use std::sync::OnceLock;

    use bex2_scheduler::{SchedulerWakeGate, TaskReport};

    static CLS: AtomicUsize = AtomicUsize::new(0);
    static CHANNEL: OnceLock<(Arc<ChannelInner>, Arc<SchedulerWakeGate>)> = OnceLock::new();
    static FIRED: AtomicBool = AtomicBool::new(false);
    static REPORTS: AtomicUsize = AtomicUsize::new(0);
    static EARLY_REPORTS: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn callback(_ctx: *mut std::ffi::c_void) {
        FIRED.store(true, Ordering::SeqCst);
    }
    fn on_deadlock(report: &TaskReport) {
        assert_eq!(report.tasks.len(), 1);
        REPORTS.fetch_add(1, Ordering::SeqCst);
        if !FIRED.load(Ordering::SeqCst) {
            EARLY_REPORTS.fetch_add(1, Ordering::SeqCst);
        }
        let (channel, gate) = CHANNEL.get().unwrap();
        for (task, generation) in channel.close() {
            unsafe { gate.wake_task(task, generation) };
        }
    }
    unsafe extern "C" fn root(
        mut w: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let cls = CLS.load(Ordering::Acquire) as *const u8;
        let ch = unsafe { helper_channel_new(w, cls, 0) };
        let sched = unsafe { &*bex2_scheduler::current_scheduler().unwrap() };
        let inner = extract_rust_handle_arc::<ChannelInner>(ch).unwrap();
        assert!(CHANNEL.set((inner, sched.wake_gate())).is_ok());
        sched.on_deadlock(on_deadlock);
        sched.arm_native_timer_cancellable(
            monotonic_now_ns() + 200_000_000,
            callback,
            ptr::null_mut(),
        );
        let status;
        (w, status, _) = unsafe { helper_channel_recv(w, ch, 0) };
        unsafe { *out = Value::int(i64::from(status)) };
        w
    }

    let closed = i64::from(CHANNEL_WAIT_CLOSED);
    run_rust_class_test("baml.sync.Channel", &CLS, 1, root, closed);
    assert_eq!(REPORTS.load(Ordering::SeqCst), 1);
    assert_eq!(EARLY_REPORTS.load(Ordering::SeqCst), 0);
}

/// A burst of tasks leaves more stacks than the pool keeps. The preemption monitor, asleep
/// by the time the first trim is due, still has to give their memory back.
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
#[test]
fn stacks_are_trimmed_while_nothing_runs() {
    const BURST: usize = 2 * MAX_POOLED_STACKS;

    unsafe extern "C" fn wait(
        w: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        _out: *mut Value,
    ) -> *mut OSWorker {
        unsafe { task_sleep_ns(w, 50_000_000, false) }
    }
    unsafe extern "C" fn root(
        mut w: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        for i in 0..BURST {
            w = unsafe { helper_spawn_global(w, wait, i) };
        }
        for i in 0..BURST {
            (w, _) = unsafe { helper_await_global(w, i) };
        }
        let sched = unsafe { &*bex2_scheduler::current_scheduler().unwrap() };
        assert_ne!(sched.stacks.trim_deadline_ns(), u64::MAX);
        // In one go, because every run wakes the monitor.
        w = unsafe { task_sleep_ns(w, 2_000_000_000, false) };
        assert_eq!(sched.stacks.trim_deadline_ns(), u64::MAX);
        unsafe { *out = Value::int(i64::try_from(sched.stacks.warm_count()).unwrap()) };
        w
    }

    let warm = run_int_root(1, BURST, root);
    assert_eq!(warm, i64::try_from(MAX_POOLED_STACKS).unwrap());
}

/// The callback of a native timer has to run on time even if every worker is busy with a
/// task that does not pause.
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
#[test]
fn timer_callback_runs_while_all_workers_are_busy() {
    static FIRED: AtomicBool = AtomicBool::new(false);

    unsafe extern "C" fn callback(_ctx: *mut std::ffi::c_void) {
        FIRED.store(true, Ordering::SeqCst);
    }
    unsafe extern "C" fn nothing(
        w: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        _out: *mut Value,
    ) -> *mut OSWorker {
        w
    }
    unsafe extern "C" fn root(
        mut w: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        w = unsafe { helper_spawn_global(w, nothing, 0) };
        (w, _) = unsafe { helper_await_global(w, 0) };
        let sched = unsafe { &*bex2_scheduler::current_scheduler().unwrap() };
        sched.arm_native_timer_cancellable(
            bex2_scheduler::monotonic_now_ns() + 5_000_000,
            callback,
            ptr::null_mut(),
        );
        let start = Instant::now();
        while !FIRED.load(Ordering::SeqCst) && start.elapsed() < Duration::from_secs(5) {
            std::hint::spin_loop();
        }
        unsafe { *out = Value::int(i64::from(FIRED.load(Ordering::SeqCst))) };
        w
    }

    assert_eq!(run_int_root(1, 1, root), 1, "the timer never fired");
}

/// The worker blocked in the I/O poller also watches the timers. When it leaves
/// with a task to run, another worker must take over.
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
#[test]
fn timers_stay_watched_when_the_poller_takes_a_task() {
    use std::ffi::c_void;

    use bex2_scheduler::{IoPollerOps, IoWakeCallbackFn, register_io_poller_raw};

    static TASK: AtomicUsize = AtomicUsize::new(0);
    static GENERATION: AtomicU32 = AtomicU32::new(0);
    static WAITING: AtomicBool = AtomicBool::new(false);
    static READY: AtomicBool = AtomicBool::new(false);
    static KICKED: AtomicBool = AtomicBool::new(false);
    static SLEPT_MS: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn poll_nonblocking(
        _state: *mut c_void,
        _cb: IoWakeCallbackFn,
        _ctx: *mut c_void,
    ) -> usize {
        0
    }
    /// Reports the one waiter ready 10 ms into a wait that has a timeout, that
    /// is once the timer is armed.
    unsafe extern "C" fn poll_blocking(
        _state: *mut c_void,
        _waker: *mut c_void,
        timeout_ns: u64,
        cb: IoWakeCallbackFn,
        ctx: *mut c_void,
    ) -> usize {
        let start = Instant::now();
        let timeout = Duration::from_nanos(timeout_ns.min(5_000_000_000));
        while !KICKED.swap(false, Ordering::SeqCst) && start.elapsed() < timeout {
            if timeout_ns != u64::MAX
                && start.elapsed() > Duration::from_millis(10)
                && WAITING.swap(false, Ordering::SeqCst)
            {
                READY.store(true, Ordering::SeqCst);
                let task = TASK.load(Ordering::SeqCst) as *mut u8;
                unsafe { cb(ctx, task, GENERATION.load(Ordering::SeqCst), ptr::null()) };
                return 1;
            }
            thread::sleep(Duration::from_micros(200));
        }
        0
    }
    unsafe extern "C" fn waker_new(_state: *mut c_void) -> *mut c_void {
        ptr::dangling_mut::<u8>().cast()
    }
    unsafe extern "C" fn waker_free(_waker: *mut c_void) {}
    unsafe extern "C" fn wake(_waker: *mut c_void) {
        KICKED.store(true, Ordering::SeqCst);
    }
    unsafe extern "C" fn has_waiters(_state: *mut c_void) -> u8 {
        u8::from(WAITING.load(Ordering::SeqCst))
    }
    static POLLER: IoPollerOps = IoPollerOps {
        poll_nonblocking,
        poll_blocking,
        waker_new,
        waker_free,
        wake,
        has_waiters,
    };

    unsafe extern "C" fn poll_op(worker: *mut OSWorker, _op: *mut c_void, _out: *mut Value) -> u64 {
        if READY.load(Ordering::SeqCst) {
            return NATIVE_ASYNC_DONE;
        }
        let task = unsafe { (&*worker).ext.current_task.cast::<BexTask>() };
        TASK.store(task as usize, Ordering::SeqCst);
        GENERATION.store(
            unsafe { (*task).generation(Ordering::Acquire) },
            Ordering::SeqCst,
        );
        WAITING.store(true, Ordering::SeqCst);
        NATIVE_ASYNC_WAIT
    }
    unsafe extern "C" fn drop_op(_worker: *mut OSWorker, _op: *mut c_void) {}
    static ASYNC_OPS: NativeAsyncOps = NativeAsyncOps {
        poll: poll_op,
        drop_op,
    };

    unsafe extern "C" fn io_then_busy(
        mut w: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        _out: *mut Value,
    ) -> *mut OSWorker {
        let op = ptr::dangling_mut::<u8>().cast();
        (w, _) = unsafe { task_async_await(w, op, false) };
        thread::sleep(Duration::from_millis(500));
        w
    }
    unsafe extern "C" fn sleeper(
        mut w: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        _out: *mut Value,
    ) -> *mut OSWorker {
        let start = Instant::now();
        w = unsafe { task_sleep_ns(w, 50_000_000, false) };
        SLEPT_MS.store(
            usize::try_from(start.elapsed().as_millis()).unwrap(),
            Ordering::SeqCst,
        );
        w
    }
    unsafe extern "C" fn root(
        mut w: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        w = unsafe { helper_spawn_global(w, sleeper, 0) };
        w = unsafe { helper_spawn_global(w, io_then_busy, 1) };
        (w, _) = unsafe { helper_await_global(w, 0) };
        (w, _) = unsafe { helper_await_global(w, 1) };
        unsafe { *out = Value::int(i64::try_from(SLEPT_MS.load(Ordering::SeqCst)).unwrap()) };
        w
    }

    unsafe { register_native_async_ops(&raw const ASYNC_OPS) };
    assert!(unsafe { register_io_poller_raw(&raw const POLLER, ptr::null_mut()) });
    let slept = run_int_root(4, 2, root);
    assert!(READY.load(Ordering::SeqCst));
    assert!(slept < 300, "a 50 ms sleep took {slept} ms");
}

/// Spawning on a scheduler that has shut down must not start threads that
/// nothing will ever stop.
#[test]
fn spawn_after_shutdown_does_not_leak_the_scheduler() {
    let rt = Runtime::new(0, StackMaps::empty(), ptr::null());
    let mut worker = OSWorker::new(Arc::clone(&rt));
    let sched = Scheduler::with_worker_count(rt, 2);
    drop(sched.spawn_native_future(async {}));
    sched.shutdown_background_workers(&mut worker);
    drop(sched.spawn_native_future(async {}));
    let weak = Arc::downgrade(&sched);
    drop(sched);
    assert_eq!(weak.strong_count(), 0);
}

/// The preemption monitor alone does not keep a scheduler alive.
#[test]
fn preemption_monitor_does_not_keep_the_scheduler_alive() {
    let rt = Runtime::new(0, StackMaps::empty(), ptr::null());
    let sched = Scheduler::with_worker_count(rt, 1);
    drop(sched.spawn_native_future(async {}));
    let weak = Arc::downgrade(&sched);
    drop(sched);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while weak.strong_count() != 0 {
        assert!(std::time::Instant::now() < deadline, "leaked the scheduler");
        thread::sleep(Duration::from_millis(1));
    }
}

/// A timer or future given a gate belongs to that gate's scheduler, even when
/// the call comes from another scheduler's worker.
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
#[test]
fn a_gate_decides_the_scheduler_of_timers_and_futures() {
    use std::{ffi::c_void, sync::atomic::AtomicU64};

    use bex2_scheduler::{
        TimerHandle, baml_rt_arm_native_timer_cancellable, baml_rt_cancel_native_timer,
        baml_rt_drop_native_future_handle, baml_rt_spawn_native_future_on_gate, current_scheduler,
    };

    static GATE_A: AtomicUsize = AtomicUsize::new(0);
    static GATE_B: AtomicUsize = AtomicUsize::new(0);
    static TIMER_A: AtomicU64 = AtomicU64::new(0);
    static TIMER_B: AtomicU64 = AtomicU64::new(0);
    static POLLED_ON: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn no_callback(_ctx: *mut c_void) {}
    unsafe extern "C" fn record_scheduler(_data: *mut c_void, _waker: *const c_void) -> u8 {
        let sched = current_scheduler().map_or(1, |s| s as usize);
        POLLED_ON.store(sched, Ordering::SeqCst);
        0
    }
    unsafe fn arm(gate: &AtomicUsize) -> u64 {
        unsafe {
            baml_rt_arm_native_timer_cancellable(
                gate.load(Ordering::SeqCst) as *const c_void,
                monotonic_now_ns() + 60_000_000_000,
                no_callback,
                ptr::null_mut(),
            )
        }
    }
    unsafe extern "C" fn root_on_a(
        w: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        TIMER_A.store(unsafe { arm(&GATE_A) }, Ordering::SeqCst);
        unsafe { *out = Value::int(0) };
        w
    }
    unsafe extern "C" fn root_on_b(
        w: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        TIMER_B.store(unsafe { arm(&GATE_B) }, Ordering::SeqCst);
        let gate_a = GATE_A.load(Ordering::SeqCst) as *const c_void;
        let cancelled =
            unsafe { baml_rt_cancel_native_timer(gate_a, TIMER_A.load(Ordering::SeqCst)) };
        let future = unsafe {
            baml_rt_spawn_native_future_on_gate(
                gate_a,
                ptr::null_mut(),
                record_scheduler,
                no_callback,
            )
        };
        unsafe { baml_rt_drop_native_future_handle(future) };
        unsafe { *out = Value::int(i64::from(cancelled)) };
        w
    }

    let start = || {
        let rt = Runtime::new(0, StackMaps::empty(), ptr::null());
        let worker = OSWorker::new(Arc::clone(&rt));
        (worker, Scheduler::with_worker_count(rt, 1))
    };
    let (mut worker_a, a) = start();
    let (mut worker_b, b) = start();
    let (gate_a, gate_b) = (a.wake_gate(), b.wake_gate());
    GATE_A.store(Arc::as_ptr(&gate_a) as usize, Ordering::SeqCst);
    GATE_B.store(Arc::as_ptr(&gate_b) as usize, Ordering::SeqCst);

    unsafe { a.run_rust_root_task(&mut worker_a, root_on_a, ptr::null(), 0) };
    let cancelled = unsafe { b.run_rust_root_task(&mut worker_b, root_on_b, ptr::null(), 0) };
    assert_eq!(cancelled.as_int(), Some(1));
    assert!(!gate_a.cancel_timer(TimerHandle(TIMER_A.load(Ordering::SeqCst))));
    assert!(gate_b.cancel_timer(TimerHandle(TIMER_B.load(Ordering::SeqCst))));

    // The future waits in A's queue until A runs again.
    assert_eq!(POLLED_ON.load(Ordering::SeqCst), 0);
    let serving = Arc::clone(&a);
    let server = thread::spawn(move || {
        let mut worker = OSWorker::new(Arc::clone(&serving.runtime));
        serving.serve(&mut worker);
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    while POLLED_ON.load(Ordering::SeqCst) == 0 {
        assert!(Instant::now() < deadline, "the future never ran");
        thread::yield_now();
    }
    a.request_shutdown();
    server.join().unwrap();
    assert_eq!(POLLED_ON.load(Ordering::SeqCst), Arc::as_ptr(&a) as usize);
}

// ----------------------------------------------------------------------------
// Completion order, cancel tokens and stacks
// ----------------------------------------------------------------------------

/// A task gives back its semaphores before its future settles, so code that
/// awaited it never finds them still taken.
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
mod semaphores_release_before_the_future_settles {
    use std::{ffi::c_void, sync::OnceLock};

    use bex2_scheduler::internals::{Need, SemaphoreInner};

    use super::*;

    static SEM: OnceLock<Arc<SemaphoreInner>> = OnceLock::new();
    static FINISH: AtomicBool = AtomicBool::new(false);
    static HELD_AT_SETTLE: AtomicUsize = AtomicUsize::new(usize::MAX);

    /// Takes the semaphore as a `Plan.semaphores` spawn does.
    unsafe fn hold_semaphore(w: *mut OSWorker) {
        let sched = Scheduler::from_worker(unsafe { &*w }).unwrap();
        let need = Need::Slot(Arc::clone(SEM.get().unwrap()));
        unsafe {
            let task = (&*w).ext.current_task.cast::<BexTask>();
            let task_gen = (*task).generation(Ordering::Acquire);
            let ticket = sched.admissions.request(vec![need], task, task_gen);
            assert!(ticket.is_granted());
            (*task).admission = Some(ticket);
        }
    }

    /// Runs inside settlement, between the future's final state and the
    /// return to the finishing task's scheduler step.
    unsafe extern "C" fn on_settle(_ctx: *mut c_void) {
        HELD_AT_SETTLE.store(SEM.get().unwrap().active_count(), Ordering::SeqCst);
    }

    #[test]
    fn seen_from_a_settle_callback() {
        unsafe extern "C" fn child(
            mut w: *mut OSWorker,
            _args: *const Value,
            _argc: usize,
            _out: *mut Value,
        ) -> *mut OSWorker {
            unsafe { hold_semaphore(w) };
            while !FINISH.load(Ordering::SeqCst) {
                w = unsafe { task_yield(w) };
            }
            w
        }
        unsafe extern "C" fn root(
            mut w: *mut OSWorker,
            _args: *const Value,
            _argc: usize,
            out: *mut Value,
        ) -> *mut OSWorker {
            w = unsafe { helper_spawn_global(w, child, 0) };
            let sched = Scheduler::from_worker(unsafe { &*w }).unwrap();
            let fut = value_as_raw_ptr(unsafe { (&*w).get_global(0) }).cast::<FutureObject>();
            let pending =
                unsafe { sched.register_future_callback(fut, on_settle, ptr::null_mut()) };
            assert!(pending);
            FINISH.store(true, Ordering::SeqCst);
            (w, _) = unsafe { helper_await_global(w, 0) };
            unsafe { *out = Value::int(0) };
            w
        }
        SEM.set(SemaphoreInner::new(1)).ok().unwrap();
        run_int_root(2, 1, root);
        assert_eq!(HELD_AT_SETTLE.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn seen_from_an_await_on_another_worker() {
        unsafe extern "C" fn child(
            w: *mut OSWorker,
            _args: *const Value,
            _argc: usize,
            _out: *mut Value,
        ) -> *mut OSWorker {
            unsafe { hold_semaphore(w) };
            w
        }
        unsafe extern "C" fn root(
            mut w: *mut OSWorker,
            _args: *const Value,
            _argc: usize,
            out: *mut Value,
        ) -> *mut OSWorker {
            let sem = SEM.get().unwrap();
            let mut early = 0;
            for _ in 0..200_000 {
                w = unsafe { helper_spawn_global(w, child, 0) };
                (w, _) = unsafe { helper_await_global(w, 0) };
                if sem.active_count() != 0 {
                    early += 1;
                    while sem.active_count() != 0 {
                        std::hint::spin_loop();
                    }
                }
            }
            unsafe { *out = Value::int(early) };
            w
        }
        SEM.set(SemaphoreInner::new(1)).ok().unwrap();
        assert_eq!(run_int_root(2, 1, root), 0);
    }
}

/// Awaits that end early, here by cancellation as a timeout does, must leave
/// nothing behind on a long-running future. A collection moves that future while
/// it is awaited, so the wait has to follow it.
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
#[test]
fn cancelled_awaits_leave_no_waiter_on_the_future() {
    static AWAITING: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn long_running(
        w: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        _out: *mut Value,
    ) -> *mut OSWorker {
        unsafe { task_sleep_ns(w, 600_000_000_000, false) }
    }
    unsafe extern "C" fn awaiter(
        w: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        _out: *mut Value,
    ) -> *mut OSWorker {
        AWAITING.fetch_add(1, Ordering::SeqCst);
        unsafe { helper_await_global(w, 0) }.0
    }
    unsafe extern "C" fn root(
        mut w: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let waiters = |w: *mut OSWorker| {
            let fut = value_as_raw_ptr(unsafe { (&*w).get_global(0) }).cast::<FutureObject>();
            unsafe { (*fut).state.load(Ordering::SeqCst) }
        };
        w = unsafe { helper_spawn_global(w, long_running, 0) };
        let mut parked = 0;
        for round in 1..=10_000 {
            w = unsafe { helper_spawn_global(w, awaiter, 1) };
            while AWAITING.load(Ordering::SeqCst) < round {
                w = unsafe { task_yield(w) };
            }
            parked += i64::from(waiters(w) != FUTURE_PENDING);
            if round % 1_000 == 0 {
                unsafe { (&mut *w).collect(0) };
            }
            let (hdr, pay) = value_to_parts(unsafe { (&*w).get_global(1) });
            unsafe { baml_rt_future_cancel(w, hdr, pay) };
            (w, _) = unsafe { helper_await_global(w, 1) };
            unsafe { (*w).clear_exception() };
            assert_eq!(waiters(w), FUTURE_PENDING, "round {round} left a waiter");
        }
        let (hdr, pay) = value_to_parts(unsafe { (&*w).get_global(0) });
        unsafe { baml_rt_future_cancel(w, hdr, pay) };
        (w, _) = unsafe { helper_await_global(w, 0) };
        unsafe { (*w).clear_exception() };
        unsafe { *out = Value::int(parked) };
        w
    }

    // With one worker, every awaiter has parked by the time the root runs again.
    assert_eq!(run_int_root(1, 2, root), 10_000);
}

/// `any` of an `any` still fires after the program drops the token between them.
#[test]
fn nested_any_token_fires_after_the_middle_token_is_dropped() {
    let source = CancelTokenInner::new();
    let outer = {
        let middle = CancelTokenInner::any(&[Arc::clone(&source)]);
        CancelTokenInner::any(&[middle])
    };
    assert!(source.fire(&mut Vec::new()));
    assert!(outer.is_cancelled());
}

/// `token = any([token, ..])` in a loop builds a chain that must not be dropped
/// recursively.
#[test]
fn long_any_token_chain_drops_without_overflowing_the_stack() {
    let source = CancelTokenInner::new();
    let mut token = Arc::clone(&source);
    for _ in 0..200_000 {
        token = CancelTokenInner::any(&[token]);
    }
    drop(token);
    assert!(source.fire(&mut Vec::new()));
}

/// Each task of a chain inherits the token of the one that spawned it, and is
/// also given it directly. The token must not pile up along the chain.
#[test]
fn a_token_is_held_once_along_a_spawn_chain() {
    use bex2_scheduler::internals::CancelNode;

    let node = |i: usize| {
        let node = Box::new(CancelNode::new(ptr::without_provenance_mut::<BexTask>(
            i * 16,
        )));
        node.activate(1);
        Box::into_raw(node)
    };
    let token = CancelTokenInner::new();
    let mut wakes = Vec::new();
    let mut current = node(1);
    unsafe { CancelNode::attach_ext_token(current, 1, &token, &mut wakes) };
    for i in 2..50 {
        let next = node(i);
        // The steps of a spawn with a token, then of the parent finishing.
        unsafe {
            CancelNode::link_child(current, next, 0, &mut wakes);
            CancelNode::attach_ext_token(next, 1, &token, &mut wakes);
            CancelNode::finish(current, &mut wakes);
        }
        assert_eq!(Arc::strong_count(&token), 2, "held here and by one task");
        drop(unsafe { Box::from_raw(current) });
        current = next;
    }
    assert!(wakes.is_empty());
    // One registration, so firing reaches the last task once.
    assert!(token.fire(&mut wakes));
    assert_eq!(wakes, vec![(unsafe { (*current).owner_task() }, 1)]);
    drop(unsafe { Box::from_raw(current) });
}

/// Cancelling a finished task must not reach the children it still adopts from
/// tasks that finish at the same time.
#[test]
fn cancelling_a_finished_node_spares_its_children() {
    use bex2_scheduler::internals::CancelNode;

    let [parent, child] = [1, 2].map(|i| {
        let node = CancelNode::new(ptr::without_provenance_mut::<BexTask>(i * 16));
        node.activate(1);
        Box::into_raw(Box::new(node))
    });
    let mut wakes = Vec::new();
    unsafe {
        CancelNode::link_child(parent, child, 0, &mut wakes);
        CancelNode::finish(parent, &mut wakes);
        assert!(!CancelNode::cancel_subtree(parent, 1, &mut wakes));
        assert!(!(*parent).is_cancelled());
        assert!(!(*child).is_cancelled());
        drop((Box::from_raw(parent), Box::from_raw(child)));
    }
    assert!(wakes.is_empty());
}

/// Huge pages would back each lightly used stack with 2 MiB of memory.
#[cfg(target_os = "linux")]
#[test]
fn stack_arenas_opt_out_of_huge_pages() {
    if !std::path::Path::new("/sys/kernel/mm/transparent_hugepage").exists() {
        return;
    }
    let pool = BexStackArenaPool::with_guard_pages(128 * 1024, 1, false);
    let stack = pool.acquire_task_stack();
    let addr = stack.stack_lo() as usize;
    let smaps = std::fs::read_to_string("/proc/self/smaps").unwrap();
    let mut in_arena = false;
    for line in smaps.lines() {
        if let Some((start, end)) = line
            .split_once(' ')
            .and_then(|(range, _)| range.split_once('-'))
            && let (Ok(start), Ok(end)) = (
                usize::from_str_radix(start, 16),
                usize::from_str_radix(end, 16),
            )
        {
            in_arena = (start..end).contains(&addr);
        } else if in_arena && let Some(flags) = line.strip_prefix("VmFlags:") {
            assert!(flags.split_whitespace().any(|f| f == "nh"), "{line}");
            return;
        }
    }
    panic!("no mapping holds the stack");
}

// ----------------------------------------------------------------------------
// Ready, cancelled and shielded waits
// ----------------------------------------------------------------------------

#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
mod waits {
    use std::sync::{Mutex, MutexGuard};

    use bex2_abi::TAG_OBJ_ARRAY;
    use bex2_scheduler::{
        BexTaskRef, baml_rt_await_any, baml_rt_await_slow, baml_rt_semaphore_wait_permit,
        baml_rt_sleep,
        internals::{Need, SemaphoreInner, TASK_PARKED, Ticket},
        value_as_future,
    };

    use super::*;

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Kind {
        Future,
        AnyFuture,
        Sleep,
        AsyncOp,
        Permit,
        Channel,
    }

    /// When the wait is cancelled, and when what it waits for happens.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Order {
        /// It parks, and becomes ready.
        ParkReady,
        /// It parks, and is cancelled.
        ParkCancel,
        /// As before, but shielded, so that it goes on until it is ready.
        ParkCancelShielded,
        /// Both are so before it starts.
        BothFirst,
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum End {
        Value,
        Cancelled,
    }

    struct Case {
        kind: Kind,
        order: Order,
        semaphore: Arc<SemaphoreInner>,
        /// Holds the only slot of `semaphore`.
        holder: Option<Arc<Ticket>>,
        waiting: Option<Arc<Ticket>>,
        waiter: BexTaskRef,
        go: bool,
        end: Option<End>,
    }

    static CASE: Mutex<Option<Case>> = Mutex::new(None);
    static SCHED: Mutex<Option<Arc<Scheduler>>> = Mutex::new(None);
    static OP: ExternalOp = ExternalOp::new();

    /// The globals: the future of the waiting task, a pending future, an array with it,
    /// and a channel.
    const WAITER: usize = 0;
    const FUTURE: usize = 1;
    const ARRAY: usize = 2;
    const CHANNEL: usize = 3;
    const SLEEP: Duration = Duration::from_millis(20);

    fn with_case<R>(f: impl FnOnce(&mut Case) -> R) -> R {
        let mut case: MutexGuard<'_, Option<Case>> = CASE.lock().unwrap();
        f(case.as_mut().unwrap())
    }

    fn sched() -> Arc<Scheduler> {
        Arc::clone(SCHED.lock().unwrap().as_ref().unwrap())
    }

    unsafe extern "C" fn waiter(
        mut w: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        _out: *mut Value,
    ) -> *mut OSWorker {
        let me = unsafe { BexTaskRef::from_raw((&*w).ext.current_task.cast::<BexTask>()) };
        with_case(|case| case.waiter = me);
        while !with_case(|case| case.go) {
            w = unsafe { task_yield(w) };
        }
        let (kind, order, semaphore) =
            with_case(|case| (case.kind, case.order, Arc::clone(&case.semaphore)));
        let shielded = u64::from(order == Order::ParkCancelShielded);
        let global = |slot| value_to_parts(unsafe { (&*w).get_global(slot) });
        let value_stub =
            |stub, (hdr, pay)| unsafe { task_call_stub(w, stub, [hdr, pay, shielded]) };
        (w, _) = match kind {
            Kind::Future => value_stub(baml_rt_await_slow as *const (), global(FUTURE)),
            Kind::AnyFuture => value_stub(baml_rt_await_any as *const (), global(ARRAY)),
            Kind::Sleep => {
                let delay = match order {
                    Order::ParkCancel => Duration::from_secs(60),
                    Order::BothFirst => Duration::ZERO,
                    Order::ParkReady | Order::ParkCancelShielded => SLEEP,
                };
                let delay = Value::int(i64::try_from(delay.as_nanos()).unwrap());
                value_stub(baml_rt_sleep as *const (), value_to_parts(delay))
            }
            Kind::AsyncOp => unsafe { task_async_await(w, OP.as_op_ptr(), shielded != 0) },
            Kind::Permit => {
                let need = vec![Need::Slot(semaphore)];
                let ticket = sched().admissions.request(need, me.ptr, me.generation);
                with_case(|case| case.waiting = Some(Arc::clone(&ticket)));
                let (hdr, pay) = value_to_parts(unsafe { (&mut *w).alloc_rust_arc(None, ticket) });
                let stub = baml_rt_semaphore_wait_permit as *const ();
                unsafe { task_call_stub(w, stub, [hdr, pay, shielded]) }
            }
            Kind::Channel => {
                let (_, channel) = global(CHANNEL);
                let mut out = Value::NULL;
                let flags = usize::try_from(shielded << 1).unwrap();
                let w = unsafe { bridge_channel_wait(w, 0, 0, channel, flags, 0, &raw mut out) };
                (w, out)
            }
        };
        let end = if unsafe { (&*w).has_exception() } {
            unsafe { (&mut *w).clear_exception() };
            End::Cancelled
        } else {
            End::Value
        };
        with_case(|case| case.end = Some(end));
        w
    }

    /// Makes what the waiting task waits for happen.
    unsafe fn make_ready(w: *mut OSWorker) {
        let sched = sched();
        let gate = sched.wake_gate();
        let (kind, waiter) = with_case(|case| (case.kind, case.waiter));
        match kind {
            Kind::Future | Kind::AnyFuture => unsafe {
                let future = value_as_future((&*w).get_global(FUTURE)).unwrap();
                let wake = |task, task_gen| gate.wake_task(task, task_gen);
                let heap = (&*w).heap();
                future_settle(heap, future, FUTURE_READY, Value::int(7), Value::NULL, wake);
            },
            Kind::Sleep => {}
            Kind::AsyncOp => {
                OP.ready.store(true, Ordering::SeqCst);
                unsafe { gate.wake_task_from_io(waiter.ptr, waiter.generation) };
            }
            Kind::Permit => {
                let holder = with_case(|case| case.holder.take()).unwrap();
                for (task, task_gen) in sched.admissions.release(&holder) {
                    unsafe { gate.wake_task(task, task_gen) };
                }
            }
            Kind::Channel => {
                let (hdr, pay) = value_to_parts(unsafe { (&*w).get_global(CHANNEL) });
                let (item_hdr, item_pay) = value_to_parts(Value::int(7));
                let status =
                    unsafe { baml_rt_channel_try_send_fast(w, hdr, pay, item_hdr, item_pay) };
                assert_eq!(status, i64::from(CHANNEL_WAIT_OK));
            }
        }
    }

    unsafe extern "C" fn root(
        mut w: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        _out: *mut Value,
    ) -> *mut OSWorker {
        unsafe {
            let worker = &mut *w;
            let future = worker.alloc_future_val(0);
            worker.set_global(FUTURE, future);
            let unknown = worker.sentinels().unknown_type;
            let elements = [worker.get_global(FUTURE)];
            let array = worker.alloc_array(unknown, &elements);
            let array = Value::object(TAG_OBJ_ARRAY, array.cast());
            worker.set_global(ARRAY, array);
            let channel = helper_channel_new(w, ptr::null(), 1);
            (&mut *w).set_global(CHANNEL, channel);
            w = helper_spawn_global(w, waiter, WAITER);
        }
        let cancel = |w: *mut OSWorker| {
            let (hdr, pay) = value_to_parts(unsafe { (&*w).get_global(WAITER) });
            assert_eq!(unsafe { baml_rt_future_cancel(w, hdr, pay) }, 1);
        };
        let order = with_case(|case| case.order);
        while with_case(|case| case.waiter.is_null()) {
            w = unsafe { task_yield(w) };
        }
        if order == Order::BothFirst {
            unsafe { make_ready(w) };
            cancel(w);
        }
        with_case(|case| case.go = true);
        if order != Order::BothFirst {
            let waiter = with_case(|case| case.waiter);
            while unsafe { &*waiter.ptr }.state(Ordering::SeqCst) != TASK_PARKED {
                w = unsafe { task_yield(w) };
            }
            if order != Order::ParkReady {
                cancel(w);
            }
            if order == Order::ParkCancelShielded {
                // It is woken, finds itself shielded, and parks again.
                w = unsafe { task_sleep_ns(w, 1_000_000, false) };
                assert_eq!(with_case(|case| case.end), None, "the shield did not hold");
            }
            if order != Order::ParkCancel {
                unsafe { make_ready(w) };
            }
        }
        (w, _) = unsafe { helper_await_global(w, WAITER) };
        if unsafe { (&*w).has_exception() } {
            unsafe { (&mut *w).clear_exception() };
        }

        // The wait left nothing behind.
        if with_case(|case| case.kind) == Kind::Permit {
            let (semaphore, waiting, holder) = with_case(|case| {
                let waiting = case.waiting.take().unwrap();
                (Arc::clone(&case.semaphore), waiting, case.holder.take())
            });
            let admissions = &sched().admissions;
            for ticket in [Some(waiting), holder].into_iter().flatten() {
                assert_eq!(admissions.release(&ticket).into_iter().count(), 0);
            }
            assert_eq!((semaphore.active_count(), semaphore.queued_count()), (0, 0));
        }
        let channel = unsafe { (&*w).get_global(CHANNEL) };
        let channel = extract_rust_handle_arc::<ChannelInner>(channel).unwrap();
        assert_eq!(channel.parked_waiter_count(false), 0);
        w
    }

    fn run(kind: Kind, order: Order) -> End {
        let semaphore = SemaphoreInner::new(1);
        let rt = Runtime::new(4, StackMaps::empty(), ptr::null());
        let mut worker = OSWorker::new(Arc::clone(&rt));
        let sched = Scheduler::with_worker_count(Arc::clone(&rt), 2);
        let slot = vec![Need::Slot(Arc::clone(&semaphore))];
        let holder = sched.admissions.request(slot, ptr::null_mut(), 0);
        OP.ready.store(false, Ordering::SeqCst);
        *SCHED.lock().unwrap() = Some(Arc::clone(&sched));
        *CASE.lock().unwrap() = Some(Case {
            kind,
            order,
            semaphore,
            holder: Some(holder),
            waiting: None,
            waiter: BexTaskRef::NONE,
            go: false,
            end: None,
        });
        unsafe { sched.run_rust_root_task(&mut worker, root, ptr::null(), 0) };
        assert!(!worker.has_exception());
        SCHED.lock().unwrap().take();
        sched.detach();
        let case = CASE.lock().unwrap().take().unwrap();
        case.end.expect("the waiting task did not finish")
    }

    #[test]
    fn every_wait_ends_when_it_is_ready_or_cancelled() {
        ExternalOp::register_ops();
        for kind in [
            Kind::Future,
            Kind::AnyFuture,
            Kind::Sleep,
            Kind::AsyncOp,
            Kind::Permit,
            Kind::Channel,
        ] {
            let ready_wins = matches!(kind, Kind::Future | Kind::Permit);
            for (order, expected) in [
                (Order::ParkReady, End::Value),
                (Order::ParkCancel, End::Cancelled),
                (Order::ParkCancelShielded, End::Value),
                (
                    Order::BothFirst,
                    if ready_wins {
                        End::Value
                    } else {
                        End::Cancelled
                    },
                ),
            ] {
                assert_eq!(run(kind, order), expected, "{kind:?}, {order:?}");
            }
        }
    }
}

// ----------------------------------------------------------------------------
// One task at a time
// ----------------------------------------------------------------------------

/// A task waiting for its turn is queued, and does not keep its worker from
/// polling native futures.
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
#[test]
fn a_task_waiting_for_its_turn_does_not_block_its_worker() {
    static POLLED: AtomicBool = AtomicBool::new(false);
    static SCHED: std::sync::OnceLock<std::sync::Weak<Scheduler>> = std::sync::OnceLock::new();

    unsafe extern "C" fn other(
        worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        _out: *mut Value,
    ) -> *mut OSWorker {
        worker
    }
    /// Keeps its turn until the native future has run, while `other` waits for one.
    unsafe extern "C" fn root(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        let sched = SCHED.get().and_then(std::sync::Weak::upgrade).unwrap();
        worker = unsafe { helper_spawn_global(worker, other, 0) };
        let deadline = Instant::now() + Duration::from_secs(5);
        while !sched.has_task_waiting_for_turn() && Instant::now() < deadline {
            thread::yield_now();
        }
        let waited = sched.has_task_waiting_for_turn();
        let native = sched.spawn_native_future(async { POLLED.store(true, Ordering::SeqCst) });
        while !POLLED.load(Ordering::SeqCst) && Instant::now() < deadline {
            thread::yield_now();
        }
        let polled = POLLED.load(Ordering::SeqCst);
        drop((native, sched));
        (worker, _) = unsafe { helper_await_global(worker, 0) };
        unsafe { *out = Value::int(i64::from(waited) + 2 * i64::from(polled)) };
        worker
    }

    let rt = Runtime::new(1, StackMaps::empty(), ptr::null());
    let mut worker = OSWorker::new(Arc::clone(&rt));
    let sched = Scheduler::one_task_at_a_time_with_worker_count(Arc::clone(&rt), 2);
    SCHED.set(Arc::downgrade(&sched)).unwrap();
    let res = unsafe { sched.run_rust_root_task(&mut worker, root, ptr::null(), 0) };
    sched.detach();
    assert_eq!(res.as_int(), Some(3), "1: a task waited, 2: the future ran");
}

/// Shutdown can drop a pinned task whose turn it is. The scheduler may run another
/// root afterwards, as it does after `$init`, and that must still get a turn.
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
#[test]
fn a_dropped_pinned_task_gives_up_its_turn() {
    use std::sync::mpsc;

    use bex2_scheduler::os_thread::{OsThreadHandle, spawn_os_thread};

    static THREAD: std::sync::OnceLock<Arc<OsThreadHandle>> = std::sync::OnceLock::new();
    static SCHED: std::sync::OnceLock<std::sync::Weak<Scheduler>> = std::sync::OnceLock::new();
    static RELEASE: std::sync::Mutex<Option<mpsc::Receiver<()>>> = std::sync::Mutex::new(None);

    /// Moves to its thread, and asks for another turn whenever it gets one.
    unsafe extern "C" fn pinned(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        _out: *mut Value,
    ) -> *mut OSWorker {
        let task = unsafe { (&*worker).ext.current_task }.cast::<BexTask>();
        unsafe { (*task).os_thread = THREAD.get().cloned() };
        loop {
            worker = unsafe { task_yield(worker) };
        }
    }
    unsafe extern "C" fn hold_thread(_data: *mut std::ffi::c_void) {
        let release = RELEASE.lock().unwrap().take().unwrap();
        let _ = release.recv();
    }
    unsafe extern "C" fn nothing(_data: *mut std::ffi::c_void) {}
    unsafe extern "C" fn signal(data: *mut std::ffi::c_void) {
        drop(unsafe { Box::from_raw(data.cast::<mpsc::Sender<()>>()) });
    }
    /// Finishes while `pinned` waits for its turn and cannot get to its thread.
    unsafe extern "C" fn first_root(
        mut worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        _out: *mut Value,
    ) -> *mut OSWorker {
        worker = unsafe { helper_spawn_global(worker, pinned, 0) };
        // Lets it run until it moves to its thread.
        worker = unsafe { task_yield(worker) };
        let sched = SCHED.get().and_then(std::sync::Weak::upgrade).unwrap();
        while !sched.has_task_waiting_for_turn() {
            thread::yield_now();
        }
        let thread = THREAD.get().unwrap();
        assert!(unsafe { thread.post_callback(hold_thread, nothing, ptr::null_mut()) });
        worker
    }
    unsafe extern "C" fn second_root(
        worker: *mut OSWorker,
        _args: *const Value,
        _argc: usize,
        out: *mut Value,
    ) -> *mut OSWorker {
        unsafe { *out = Value::int(2) };
        worker
    }

    let (release, held) = mpsc::channel();
    *RELEASE.lock().unwrap() = Some(held);
    let thread = spawn_os_thread(Some("sched-dropped-turn"), None).expect("spawn os thread");
    assert!(THREAD.set(thread).is_ok());
    let rt = Runtime::new(1, StackMaps::empty(), ptr::null());
    let mut worker = OSWorker::new(Arc::clone(&rt));
    let sched = Scheduler::one_task_at_a_time_with_worker_count(Arc::clone(&rt), 1);
    SCHED.set(Arc::downgrade(&sched)).unwrap();
    unsafe { sched.run_rust_root_task(&mut worker, first_root, ptr::null(), 0) };
    // The thread gets to the pinned task after shutdown, and drops it.
    let (done, was_done) = mpsc::channel::<()>();
    let done = Box::into_raw(Box::new(done)).cast();
    assert!(unsafe { THREAD.get().unwrap().post_callback(signal, signal, done) });
    release.send(()).unwrap();
    assert!(was_done.recv().is_err());

    let res = unsafe { sched.run_rust_root_task(&mut worker, second_root, ptr::null(), 0) };
    sched.detach();
    assert_eq!(res.as_int(), Some(2));
}
