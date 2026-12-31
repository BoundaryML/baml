#![cfg(stackless)]
#![allow(
    unsafe_code,
    clippy::cast_ptr_alignment,
    clippy::cast_possible_wrap,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::missing_safety_doc
)]

use std::{
    alloc::{GlobalAlloc, Layout, System},
    ffi::c_void,
    ptr::{self, NonNull},
    sync::{
        Arc, Mutex, Once,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
};

use bex2_abi::{CleanupFn, OSWorker, RtPanic, TrampolineFn, value_to_parts};
use bex2_heap::{
    ArenaAlloc, FrameSlot, PackageArenaBuilder, PackageArenaSizer, SiteDesc, SlotKind, StackMaps,
    class_alloc_size, encode_site_table, read_string_str, register_module_sites,
    set_monotonic_clock,
};
use bex2_heap_types::{
    ArenaList, ArenaMap, ArenaOption, CalleeLayout, ClassKind, ClassObject, EntryPoint,
    FunctionIdentity, MapEntry, Object, ObjectLayout, PackageKind, PackageObject,
    RawFunctionObject, RustPayloadKind, SharedStr, ThinPtr, TombstoneObject, TypeTag, Value,
    write_header,
};
use bex2_scheduler::{
    DriverStatus, InitEntry, PackageInitId, PackageInitOutcome, RootTaskId, RootTaskOutcome,
    Scheduler, StacklessConfig, baml_rt_async_await, baml_rt_await_slow, baml_rt_collect_garbage,
    baml_rt_future_cancel, baml_rt_shield_enter, baml_rt_shield_exit, baml_rt_sleep,
    baml_rt_spawn_closure_typed, baml_rt_stack_suspend, baml_rt_yield,
    internals::{DEFAULT_TASK_STACK_USABLE, MAIN_STACK_USABLE},
    stackless::{active_worker, safepoint_or_overflow, safepoint_poll, set_resume_dispatch},
};

struct CountingAlloc;

static STACK_PROBE_SIZE: AtomicUsize = AtomicUsize::new(usize::MAX);
static LIVE_STACKS: AtomicUsize = AtomicUsize::new(0);
static PEAK_STACKS: AtomicUsize = AtomicUsize::new(0);
/// Allocations of this many bytes fail.
static REFUSED_STACK_SIZE: AtomicUsize = AtomicUsize::new(usize::MAX);

unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if layout.size() == REFUSED_STACK_SIZE.load(Ordering::Relaxed) && layout.align() == 16 {
            return ptr::null_mut();
        }
        if layout.size() == STACK_PROBE_SIZE.load(Ordering::Relaxed) && layout.align() == 16 {
            let live = LIVE_STACKS.fetch_add(1, Ordering::Relaxed) + 1;
            PEAK_STACKS.fetch_max(live, Ordering::Relaxed);
        }
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if layout.size() == STACK_PROBE_SIZE.load(Ordering::Relaxed) && layout.align() == 16 {
            LIVE_STACKS.fetch_sub(1, Ordering::Relaxed);
        }
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static GLOBAL: CountingAlloc = CountingAlloc;

#[derive(Clone, Copy, Debug)]
enum Op {
    Yield,
    Sleep(i64),
    Call(usize),
    CallKeep(usize),
    Throw,
    Catch(i64),
    Spawn(usize),
    AwaitAux,
    AwaitAuxShielded,
    CancelAux,
    AllocStr(&'static str),
    CheckStr(&'static str),
    AccToAux,
    Minor,
    Major,
    SetInt(i64),
    AddInt(i64),
    Log(i64),
    LogAcc,
    ShieldEnter,
    ShieldExit,
    Poll,
    LoopWhile(usize),
    AsyncWait,
    Recurse(usize),
    /// Starts script `n` as a package init, whose `on_done` logs `100 + n`.
    StartInit(usize),
    CancelInit,
    CollectGarbage,
    Ret,
}

static TEST_SERIAL: Mutex<()> = Mutex::new(());
static SCRIPTS: Mutex<Vec<Vec<Op>>> = Mutex::new(Vec::new());
static LOG: Mutex<Vec<i64>> = Mutex::new(Vec::new());

#[allow(dead_code)]
struct TestGuard(std::sync::MutexGuard<'static, ()>);

impl Drop for TestGuard {
    fn drop(&mut self) {
        StacklessConfig::default().apply();
        SCRIPTS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
        LOG.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
    }
}

fn test_guard() -> TestGuard {
    let guard = TEST_SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    FAKE_NOW.store(0, Ordering::SeqCst);
    StacklessConfig::default().apply();
    SCRIPTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clear();
    LOG.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clear();
    TestGuard(guard)
}

fn set_scripts(scripts: Vec<Vec<Op>>) {
    *SCRIPTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = scripts;
    LOG.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clear();
}

fn op_at(script: usize, pc: usize) -> Op {
    SCRIPTS.lock().unwrap()[script][pc]
}

fn log() -> Vec<i64> {
    LOG.lock().unwrap().clone()
}

const SITE: u32 = 1;
const THUNK: u32 = 1;
const FRAME: u32 = 64;
const PC: usize = 8;
const ACC: usize = 16;
const AUX: usize = 32;
const SCRIPT: usize = 48;
const RAW: usize = 56;

fn site_table() -> Vec<SiteDesc> {
    vec![SiteDesc {
        frame_size: FRAME,
        resume_thunk: THUNK,
        slots: vec![
            FrameSlot {
                offset: ACC as u32,
                kind: SlotKind::Value,
            },
            FrameSlot {
                offset: AUX as u32,
                kind: SlotKind::Value,
            },
            FrameSlot {
                offset: RAW as u32,
                kind: SlotKind::RawPointer,
            },
        ],
    }]
}

unsafe fn dispatch(thunk: u32, fp: usize) {
    assert_eq!(thunk, THUNK, "unknown thunk");
    unsafe { t_script(fp | 1) };
}

static SETUP: Once = Once::new();

struct Env {
    worker: Box<OSWorker>,
    sched: Arc<Scheduler>,
}

fn env() -> Env {
    SETUP.call_once(|| {
        let words: &'static [u32] = Box::leak(encode_site_table(&site_table()).into_boxed_slice());
        register_module_sites(1, words).expect("site table");
        set_resume_dispatch(Some(dispatch));
    });
    let worker = OSWorker::new_standalone(0, StackMaps::default(), ptr::null());
    let sched = Scheduler::new(Arc::clone(worker.runtime()));
    Env { worker, sched }
}

impl Env {
    fn run(&mut self) -> DriverStatus {
        self.sched.run_until_idle(&mut self.worker, None)
    }

    fn run_one(&mut self) -> DriverStatus {
        self.sched.run_until_idle(&mut self.worker, Some(0))
    }

    fn root(&mut self, script: usize) -> RootTaskId {
        unsafe {
            self.sched
                .spawn_root_task(boot_root, vec![Value::int(script as i64)], vec![])
        }
    }

    fn outcome(&self, id: RootTaskId) -> RootTaskOutcome {
        self.sched.root_outcome(id)
    }

    fn returned_int(&self, id: RootTaskId) -> i64 {
        match self.outcome(id) {
            RootTaskOutcome::Returned(v) => v.as_int().expect("int result"),
            other => panic!("expected a returned int, got {other:?}"),
        }
    }

    fn threw(&self, id: RootTaskId) -> bool {
        matches!(self.outcome(id), RootTaskOutcome::Threw { .. })
    }
}

fn w() -> &'static mut OSWorker {
    let p = active_worker();
    assert!(!p.is_null(), "no active worker");
    unsafe { &mut *p }
}

fn suspending() -> bool {
    w().is_suspending()
}

unsafe fn slot_i64(my: usize, off: usize) -> *mut i64 {
    (my + off) as *mut i64
}

unsafe fn slot_val(my: usize, off: usize) -> *mut Value {
    (my + off) as *mut Value
}

unsafe fn at_site(my: usize) {
    unsafe { ptr::write(my as *mut u32, SITE) };
    w().set_top_fp(my);
}

/// Program counter of a frame suspended by its stack check.
const PC_ENTRY: i64 = -1;

static FRAMES_ENTERED: AtomicU64 = AtomicU64::new(0);

unsafe fn f_script(fp: usize, script: usize) -> Value {
    let resume = fp & 1 != 0;
    let fp = fp & !1;
    let my;
    if resume {
        my = fp;
        let script = unsafe { *slot_i64(my, SCRIPT) } as usize;
        let pc = unsafe { *slot_i64(my, PC) };
        // At `PC_ENTRY` the frame ran out of stack before its first operation.
        let landed_on = (pc != PC_ENTRY).then(|| op_at(script, pc as usize));
        match landed_on {
            None => {}
            Some(op) => match op {
                Op::Call(_) | Op::AwaitAux | Op::AwaitAuxShielded | Op::Recurse(_) => {
                    unsafe { *slot_val(my, ACC) = w().resume_value() };
                }
                Op::AsyncWait
                | Op::Yield
                | Op::Sleep(_)
                | Op::Poll
                | Op::CallKeep(_)
                | Op::CollectGarbage => {}
                other => panic!("resumed at a non-suspending op {other:?}"),
            },
        }
        unsafe { *slot_i64(my, PC) = pc + 1 };
    } else {
        let Some(new) = fp.checked_sub(FRAME as usize) else {
            return Value::NULL;
        };
        if new < *w().ext.stack_floor {
            safepoint_or_overflow(w());
            return Value::NULL;
        }
        my = new;
        unsafe { ptr::write_bytes(my as *mut u8, 0, FRAME as usize) };
        unsafe { *slot_i64(my, SCRIPT) = script as i64 };
        FRAMES_ENTERED.fetch_add(1, Ordering::Relaxed);
        if new < w().saved_stack_limit() as usize {
            unsafe {
                *slot_i64(my, PC) = PC_ENTRY;
                at_site(my);
                baml_rt_stack_suspend();
            }
            if suspending() || w().has_exception() {
                return Value::NULL;
            }
            unsafe { *slot_i64(my, PC) = 0 };
        }
    }
    let script = unsafe { *slot_i64(my, SCRIPT) } as usize;
    loop {
        let pc = unsafe { *slot_i64(my, PC) } as usize;
        let op = op_at(script, pc);
        if w().has_exception() && !matches!(op, Op::Catch(_)) {
            return Value::NULL;
        }
        let mut next = pc + 1;
        match op {
            Op::Yield => {
                unsafe { at_site(my) };
                unsafe { baml_rt_yield() };
                if suspending() {
                    return Value::NULL;
                }
            }
            Op::Sleep(ns) => {
                unsafe { at_site(my) };
                let (h, p) = value_to_parts(Value::int(ns));
                let _ = unsafe { baml_rt_sleep(h, p, 0) };
                if suspending() {
                    return Value::NULL;
                }
            }
            Op::Call(n) => {
                unsafe { at_site(my) };
                let r = unsafe { f_script(my, n) };
                if suspending() {
                    return Value::NULL;
                }
                unsafe { *slot_val(my, ACC) = r };
            }
            Op::CallKeep(n) => {
                unsafe { at_site(my) };
                let _ = unsafe { f_script(my, n) };
                if suspending() {
                    return Value::NULL;
                }
            }
            Op::Recurse(n) => {
                let depth = unsafe { (*slot_val(my, ACC)).as_int().unwrap_or(0) };
                if depth > 0 {
                    unsafe { at_site(my) };
                    RECURSE_DEPTH.store(depth as u64 - 1, Ordering::Relaxed);
                    let r = unsafe { f_script(my, n) };
                    if suspending() {
                        return Value::NULL;
                    }
                    unsafe { *slot_val(my, ACC) = r };
                }
            }
            Op::Throw => {
                w().throw_panic(RtPanic::UserPanic("scripted throw"));
            }
            Op::Catch(n) => {
                if w().has_exception() {
                    w().clear_exception();
                    unsafe { *slot_val(my, ACC) = Value::int(n) };
                }
            }
            Op::Spawn(n) => {
                unsafe { at_site(my) };
                let entry = closure_for(child_boot(n));
                let (eh, ep) = value_to_parts(entry);
                let mut fut = Value::NULL;
                unsafe {
                    baml_rt_spawn_closure_typed(ptr::from_mut(w()), eh, ep, 0, 0, &raw mut fut);
                }
                unsafe { *slot_val(my, AUX) = fut };
            }
            Op::AwaitAux | Op::AwaitAuxShielded => {
                unsafe { at_site(my) };
                let shielded = usize::from(matches!(op, Op::AwaitAuxShielded));
                let (fh, fp_) = value_to_parts(unsafe { *slot_val(my, AUX) });
                let _ = unsafe { baml_rt_await_slow(fh, fp_, shielded) };
                if suspending() {
                    return Value::NULL;
                }
                unsafe { *slot_val(my, ACC) = w().resume_value() };
            }
            Op::CancelAux => {
                let (fh, fp_) = value_to_parts(unsafe { *slot_val(my, AUX) });
                unsafe { baml_rt_future_cancel(ptr::from_mut(w()), fh, fp_) };
            }
            Op::AllocStr(s) => {
                unsafe { at_site(my) };
                let v = w().alloc_string_val(s);
                unsafe { *slot_val(my, ACC) = v };
                let raw = v.as_ptr().unwrap().addr().as_ptr() as usize;
                unsafe { *slot_i64(my, RAW) = raw as i64 };
            }
            Op::CheckStr(s) => {
                let v = unsafe { *slot_val(my, ACC) };
                let got = unsafe { read_string_str(v) }.map(str::to_owned);
                assert_eq!(got.as_deref(), Some(s), "string in frame was corrupted");
                let addr = v.as_ptr().unwrap().addr().as_ptr() as usize;
                let raw = unsafe { *slot_i64(my, RAW) } as usize;
                assert_eq!(
                    addr, raw,
                    "raw-pointer slot not updated with the Value slot"
                );
            }
            Op::AccToAux => unsafe { *slot_val(my, AUX) = *slot_val(my, ACC) },
            Op::Minor => {
                unsafe { at_site(my) };
                let _ = w().collect_minor(0);
            }
            Op::Major => {
                unsafe { at_site(my) };
                let _ = w().collect_major(0);
            }
            Op::SetInt(n) => unsafe {
                let start = RECURSE_DEPTH.swap(u64::MAX, Ordering::Relaxed);
                *slot_val(my, ACC) = if n == i64::MIN && start != u64::MAX {
                    Value::int(start as i64)
                } else {
                    Value::int(n)
                };
            },
            Op::AddInt(n) => unsafe {
                let a = (*slot_val(my, ACC)).as_int().unwrap_or(0);
                *slot_val(my, ACC) = Value::int(a + n);
            },
            Op::Log(n) => LOG.lock().unwrap().push(n),
            Op::LogAcc => {
                let a = unsafe { (*slot_val(my, ACC)).as_int().unwrap_or(i64::MIN) };
                LOG.lock().unwrap().push(a);
            }
            Op::ShieldEnter => unsafe { baml_rt_shield_enter(ptr::from_mut(w())) },
            Op::ShieldExit => unsafe { baml_rt_shield_exit(ptr::from_mut(w())) },
            Op::Poll => {
                let fuel = w().fuel() - 1;
                w().set_fuel(fuel);
                if fuel <= 0 && safepoint_poll(w()) != 0 {
                    unsafe { at_site(my) };
                    unsafe { baml_rt_yield() };
                    if suspending() {
                        return Value::NULL;
                    }
                }
            }
            Op::LoopWhile(target) => unsafe {
                let a = (*slot_val(my, ACC)).as_int().unwrap_or(0);
                if a > 0 {
                    *slot_val(my, ACC) = Value::int(a - 1);
                    next = target;
                }
            },
            Op::AsyncWait => {
                unsafe { at_site(my) };
                let _ = unsafe { baml_rt_async_await(1, 0) };
                if suspending() {
                    return Value::NULL;
                }
            }
            Op::StartInit(n) => {
                unsafe { at_site(my) };
                let on_done = Box::new(move || LOG.lock().unwrap().push(100 + n as i64));
                let init = InitEntry::Trampoline(child_boot(n));
                let sched = Scheduler::from_worker(w()).unwrap();
                let id = unsafe { sched.spawn_package_init(w(), init, on_done) };
                *INIT.lock().unwrap() = id;
            }
            Op::CancelInit => {
                let id = INIT.lock().unwrap().unwrap();
                Scheduler::from_worker(w()).unwrap().cancel_init(id);
            }
            Op::CollectGarbage => {
                unsafe { at_site(my) };
                unsafe { baml_rt_collect_garbage(0) };
                if suspending() {
                    return Value::NULL;
                }
            }
            Op::Ret => return unsafe { *slot_val(my, ACC) },
        }
        unsafe { *slot_i64(my, PC) = next as i64 };
    }
}

static RECURSE_DEPTH: AtomicU64 = AtomicU64::new(u64::MAX);

static INIT: Mutex<Option<PackageInitId>> = Mutex::new(None);

unsafe fn t_script(fp1: usize) {
    let r = unsafe { f_script(fp1, 0) };
    if suspending() {
        return;
    }
    w().set_resume_value(r);
}

unsafe extern "C" fn boot_root(
    _worker: *mut c_void,
    args: *const Value,
    argc: usize,
    out: *mut Value,
    _type_args: *const Value,
    _type_arg_count: usize,
) {
    assert_eq!(argc, 1);
    let script = unsafe { (*args).as_int().unwrap() } as usize;
    let r = unsafe { f_script(w().top_fp(), script) };
    if suspending() {
        return;
    }
    unsafe { *out = r };
}

unsafe extern "C" fn boot_child<const N: usize>(
    _worker: *mut c_void,
    _args: *const Value,
    _argc: usize,
    out: *mut Value,
    _type_args: *const Value,
    _type_arg_count: usize,
) {
    let r = unsafe { f_script(w().top_fp(), N) };
    if suspending() {
        return;
    }
    unsafe { *out = r };
}

fn child_boot(n: usize) -> TrampolineFn {
    match n {
        0 => boot_child::<0>,
        1 => boot_child::<1>,
        2 => boot_child::<2>,
        3 => boot_child::<3>,
        4 => boot_child::<4>,
        5 => boot_child::<5>,
        6 => boot_child::<6>,
        7 => boot_child::<7>,
        _ => panic!("no child boot for script {n}"),
    }
}

fn closure_for(boot: TrampolineFn) -> Value {
    let entry =
        unsafe { EntryPoint::from_ptr(NonNull::new(boot as *const () as *mut u8).unwrap()) };
    unsafe { w().alloc_closure_from_values(entry, None, CalleeLayout::EMPTY, &[], &[]) }
}

static FAKE_NOW: AtomicU64 = AtomicU64::new(1_000);

fn fake_clock() -> u64 {
    FAKE_NOW.load(Ordering::SeqCst)
}

fn idle() -> DriverStatus {
    DriverStatus::Idle {
        next_deadline_ns: None,
    }
}

use Op::*;

#[test]
fn driver_with_nothing_spawned_is_idle() {
    let _guard = test_guard();
    let mut e = env();
    assert_eq!(e.run(), idle());
    assert_eq!(e.run_one(), idle());
    assert_eq!(e.sched.next_timer_deadline(), None);
}

#[test]
fn exception_pending_three_frames_deep_reaches_the_catching_frame() {
    let _guard = test_guard();
    set_scripts(vec![
        vec![SetInt(5), Call(1), Catch(77), Ret],
        vec![Call(2), Log(1), Ret],
        vec![Yield, Throw, Log(2), Ret],
    ]);
    let mut e = env();
    let id = e.root(0);
    assert_eq!(e.run(), idle());
    assert_eq!(e.returned_int(id), 77);
    assert!(
        log().is_empty(),
        "frames ran past a pending exception: {:?}",
        log()
    );
}

#[test]
fn uncaught_exception_several_frames_deep_fails_the_root() {
    let _guard = test_guard();
    set_scripts(vec![
        vec![Call(1), Log(0), Ret],
        vec![Yield, Call(2), Log(1), Ret],
        vec![Yield, Throw, Ret],
    ]);
    let mut e = env();
    let id = e.root(0);
    e.run();
    assert!(e.threw(id));
    assert!(log().is_empty());
}

#[test]
fn exception_after_catch_and_resuspend_in_same_frame() {
    let _guard = test_guard();
    set_scripts(vec![
        vec![Call(1), Catch(3), Yield, AddInt(1), Ret],
        vec![Yield, Throw, Ret],
    ]);
    let mut e = env();
    let id = e.root(0);
    e.run();
    assert_eq!(e.returned_int(id), 4);
}

#[test]
fn deep_suspended_stacks_resume_independently() {
    let _guard = test_guard();
    let mut scripts = Vec::new();
    for i in 0..20 {
        if i == 19 {
            scripts.push(vec![Yield, SetInt(1), Yield, Ret]);
        } else {
            scripts.push(vec![Call(i + 1), AddInt(1), Ret]);
        }
    }
    set_scripts(scripts);
    let mut e = env();
    let ids: Vec<_> = (0..200).map(|_| e.root(0)).collect();
    e.run();
    for id in ids {
        assert_eq!(e.returned_int(id), 20);
    }
}

#[test]
fn await_future_already_completed() {
    let _guard = test_guard();
    set_scripts(vec![
        vec![Spawn(1), Yield, Yield, Yield, AwaitAux, Ret],
        vec![SetInt(41), AddInt(1), Ret],
    ]);
    let mut e = env();
    let id = e.root(0);
    e.run();
    assert_eq!(e.returned_int(id), 42);
}

#[test]
fn await_future_completed_while_parked() {
    let _guard = test_guard();
    set_scripts(vec![
        vec![Spawn(1), AwaitAux, Ret],
        vec![Yield, Yield, SetInt(9), Ret],
    ]);
    let mut e = env();
    let id = e.root(0);
    e.run();
    assert_eq!(e.returned_int(id), 9);
}

#[test]
fn await_child_that_throws_deep() {
    let _guard = test_guard();
    set_scripts(vec![
        vec![Spawn(1), AwaitAux, Catch(-5), Ret],
        vec![Call(2), Ret],
        vec![Yield, Throw, Ret],
    ]);
    let mut e = env();
    let id = e.root(0);
    e.run();
    assert_eq!(e.returned_int(id), -5);
}

#[test]
fn cancel_child_suspended_deep_in_sleep() {
    let _guard = test_guard();
    set_monotonic_clock(fake_clock);
    set_scripts(vec![
        vec![Spawn(1), Yield, Yield, CancelAux, AwaitAux, Catch(-1), Ret],
        vec![Call(2), Log(1), Ret],
        vec![Call(3), Log(2), Ret],
        vec![Sleep(1_000_000_000), Log(3), Ret],
    ]);
    let mut e = env();
    let id = e.root(0);
    assert_eq!(e.run(), idle());
    assert_eq!(e.returned_int(id), -1);
    assert!(
        log().is_empty(),
        "cancelled frames kept running: {:?}",
        log()
    );
}

#[test]
fn cancel_child_while_it_is_runnable_after_yield() {
    let _guard = test_guard();
    set_scripts(vec![
        vec![Spawn(1), Yield, CancelAux, AwaitAux, Catch(-1), Ret],
        vec![Yield, Yield, Log(1), SetInt(1), Ret],
    ]);
    let mut e = env();
    let id = e.root(0);
    e.run();
    let r = e.returned_int(id);
    assert!(r == -1 || r == 1, "unexpected result {r}");
}

#[test]
fn shielded_sleep_ignores_cancellation_then_unshielded_await_sees_it() {
    let _guard = test_guard();
    set_monotonic_clock(fake_clock);
    set_scripts(vec![
        vec![Spawn(1), Yield, CancelAux, AwaitAux, Catch(-1), Ret],
        vec![
            ShieldEnter,
            Sleep(0),
            ShieldExit,
            Log(1),
            Sleep(10),
            Log(2),
            SetInt(5),
            Ret,
        ],
    ]);
    let mut e = env();
    let id = e.root(0);
    e.run();
    assert_eq!(e.returned_int(id), -1);
    assert_eq!(log(), vec![1]);
}

#[test]
fn shielded_await_of_a_sleeping_child_returns_its_value() {
    let _guard = test_guard();
    set_monotonic_clock(fake_clock);
    set_scripts(vec![
        vec![Spawn(1), AwaitAuxShielded, LogAcc, Ret],
        vec![Sleep(10), SetInt(7), Ret],
    ]);
    let mut e = env();
    let id = e.root(0);
    e.run();
    FAKE_NOW.fetch_add(10, Ordering::SeqCst);
    e.run();
    assert_eq!(e.returned_int(id), 7);
    assert_eq!(log(), vec![7]);
}

#[test]
fn double_cancel_and_cancel_after_completion_are_harmless() {
    let _guard = test_guard();
    set_scripts(vec![
        vec![Spawn(1), AwaitAux, CancelAux, CancelAux, AwaitAux, Ret],
        vec![SetInt(3), Ret],
    ]);
    let mut e = env();
    let id = e.root(0);
    e.run();
    assert_eq!(e.returned_int(id), 3);
}

#[test]
fn spawn_and_immediately_await_in_a_loop() {
    let _guard = test_guard();
    set_scripts(vec![
        vec![
            SetInt(300),
            AccToAux,
            Spawn(1),
            AwaitAux,
            LogAcc,
            SetInt(0),
            Ret,
        ],
        vec![Yield, SetInt(1), Ret],
    ]);
    let mut e = env();
    let ids: Vec<_> = (0..50).map(|_| e.root(0)).collect();
    e.run();
    for id in ids {
        assert_eq!(e.returned_int(id), 0);
    }
}

#[test]
fn tasks_spawning_tasks_spawning_tasks() {
    let _guard = test_guard();
    set_scripts(vec![
        vec![Spawn(1), AwaitAux, AddInt(1), Ret],
        vec![Spawn(2), AwaitAux, AddInt(1), Ret],
        vec![Spawn(3), AwaitAux, AddInt(1), Ret],
        vec![Yield, SetInt(100), Ret],
    ]);
    let mut e = env();
    let ids: Vec<_> = (0..300).map(|_| e.root(0)).collect();
    e.run();
    for id in ids {
        assert_eq!(e.returned_int(id), 103);
    }
}

#[test]
fn timers_with_equal_zero_and_negative_delays() {
    let _guard = test_guard();
    FAKE_NOW.store(10_000, Ordering::SeqCst);
    set_monotonic_clock(fake_clock);
    set_scripts(vec![
        vec![Sleep(500), Log(1), SetInt(1), Ret],
        vec![Sleep(500), Log(2), SetInt(2), Ret],
        vec![Sleep(0), Log(3), SetInt(3), Ret],
        vec![Sleep(-1_000_000), Log(4), SetInt(4), Ret],
        vec![Sleep(i64::MAX), Log(5), SetInt(5), Ret],
    ]);
    let mut e = env();
    let ids: Vec<_> = (0..5).map(|i| e.root(i)).collect();
    let status = e.run();
    let l = log();
    assert!(l.contains(&3) && l.contains(&4), "log {l:?}");
    assert!(!l.contains(&1) && !l.contains(&2));
    match status {
        DriverStatus::Idle {
            next_deadline_ns: Some(d),
        } => assert_eq!(d, 10_500),
        other => panic!("{other:?}"),
    }
    FAKE_NOW.store(10_500, Ordering::SeqCst);
    let status = e.run();
    assert_eq!(e.returned_int(ids[0]), 1);
    assert_eq!(e.returned_int(ids[1]), 2);
    assert!(matches!(e.outcome(ids[4]), RootTaskOutcome::Pending));
    match status {
        DriverStatus::Idle {
            next_deadline_ns: Some(d),
        } => assert!(d > 10_500, "deadline wrapped: {d}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn clock_going_backwards_does_not_fire_or_lose_timers() {
    let _guard = test_guard();
    FAKE_NOW.store(1_000_000, Ordering::SeqCst);
    set_monotonic_clock(fake_clock);
    set_scripts(vec![vec![Sleep(1_000), SetInt(1), Ret]]);
    let mut e = env();
    let id = e.root(0);
    e.run();
    FAKE_NOW.store(5, Ordering::SeqCst);
    e.run();
    assert!(matches!(e.outcome(id), RootTaskOutcome::Pending));
    FAKE_NOW.store(u64::MAX - 1, Ordering::SeqCst);
    assert_eq!(e.run(), idle());
    assert_eq!(e.returned_int(id), 1);
}

#[test]
fn fuel_one_time_slice_zero_alternates_every_poll() {
    let _guard = test_guard();
    FAKE_NOW.store(1_000, Ordering::SeqCst);
    set_monotonic_clock(fake_clock);
    StacklessConfig {
        fuel: 1,
        time_slice_ns: 0,
        ..StacklessConfig::default()
    }
    .apply();
    set_scripts(vec![
        vec![SetInt(3), Log(1), Poll, LoopWhile(1), Ret],
        vec![SetInt(3), Log(2), Poll, LoopWhile(1), Ret],
    ]);
    let mut e = env();
    let a = e.root(0);
    let b = e.root(1);
    e.run();
    assert_eq!(e.returned_int(a), 0);
    assert_eq!(e.returned_int(b), 0);
    assert_eq!(log(), vec![1, 2, 1, 2, 1, 2, 1, 2]);
}

#[test]
fn time_slice_zero_yields_even_when_the_clock_reads_zero() {
    let _guard = test_guard();
    FAKE_NOW.store(0, Ordering::SeqCst);
    set_monotonic_clock(fake_clock);
    StacklessConfig {
        fuel: 1,
        time_slice_ns: 0,
        ..StacklessConfig::default()
    }
    .apply();
    set_scripts(vec![
        vec![SetInt(2), Log(1), Poll, LoopWhile(1), Ret],
        vec![SetInt(2), Log(2), Poll, LoopWhile(1), Ret],
    ]);
    let mut e = env();
    e.root(0);
    e.root(1);
    e.run();
    assert_eq!(log(), vec![1, 2, 1, 2, 1, 2]);
}

#[test]
fn time_slice_never_runs_each_task_to_completion() {
    let _guard = test_guard();
    set_monotonic_clock(fake_clock);
    StacklessConfig {
        fuel: 1,
        time_slice_ns: u64::MAX,
        ..StacklessConfig::default()
    }
    .apply();
    set_scripts(vec![
        vec![SetInt(2), Log(1), Poll, LoopWhile(1), Ret],
        vec![SetInt(2), Log(2), Poll, LoopWhile(1), Ret],
    ]);
    let mut e = env();
    e.root(0);
    e.root(1);
    FAKE_NOW.store(u64::MAX / 2, Ordering::SeqCst);
    e.run();
    assert_eq!(log(), vec![1, 1, 1, 2, 2, 2]);
}

#[test]
fn frozen_clock_still_preempts_tasks_via_max_turn_polls() {
    let _guard = test_guard();
    FAKE_NOW.store(5_000_000, Ordering::SeqCst);
    set_monotonic_clock(fake_clock);
    StacklessConfig {
        fuel: 1,
        time_slice_ns: 10_000_000,
        max_turn_polls: 2,
        max_tick_polls: 0,
        ..StacklessConfig::default()
    }
    .apply();
    set_scripts(vec![
        vec![SetInt(3), Log(1), Poll, LoopWhile(1), Ret],
        vec![SetInt(3), Log(2), Poll, LoopWhile(1), Ret],
    ]);
    let mut e = env();
    e.root(0);
    e.root(1);
    e.run();
    assert_eq!(log(), vec![1, 1, 2, 2, 1, 1, 2, 2]);
}

#[test]
fn frozen_clock_still_yields_host_tick_via_max_tick_polls() {
    let _guard = test_guard();
    FAKE_NOW.store(9_000_000, Ordering::SeqCst);
    set_monotonic_clock(fake_clock);
    StacklessConfig {
        fuel: 1,
        time_slice_ns: 10_000_000,
        max_turn_polls: 2,
        max_tick_polls: 3,
        ..StacklessConfig::default()
    }
    .apply();
    set_scripts(vec![vec![
        SetInt(9),
        Log(1),
        Poll,
        LoopWhile(1),
        SetInt(77),
        Ret,
    ]]);
    let mut e = env();
    let id = e.root(0);
    let mut yielded_ticks = 0;
    loop {
        let status = e.sched.run_until_idle(&mut e.worker, Some(50_000_000));
        match status {
            DriverStatus::Yielded => {
                yielded_ticks += 1;
                assert!(yielded_ticks < 20, "task failed to make progress");
            }
            DriverStatus::Idle { .. } => break,
        }
    }
    assert!(
        yielded_ticks >= 2,
        "expected bounded host ticks to yield under frozen clock, got {yielded_ticks}"
    );
    assert_eq!(e.returned_int(id), 77);
}

#[test]
fn frozen_clock_max_turn_polls_preserved_across_continue_same_task() {
    let _guard = test_guard();
    FAKE_NOW.store(5_000_000, Ordering::SeqCst);
    set_monotonic_clock(fake_clock);
    StacklessConfig {
        fuel: 2,
        time_slice_ns: 10_000_000,
        max_turn_polls: 2,
        max_tick_polls: 0,
        ..StacklessConfig::default()
    }
    .apply();
    set_scripts(vec![
        vec![
            Log(1),
            Poll,
            Poll,
            Sleep(0),
            Log(1),
            Poll,
            Sleep(0),
            Log(1),
            Poll,
            Ret,
        ],
        vec![Log(2), Ret],
    ]);
    let mut e = env();
    e.root(0);
    e.root(1);
    e.run();
    assert_eq!(log(), vec![1, 1, 2, 1]);
}

#[test]
fn budget_zero_runs_one_item_per_call() {
    let _guard = test_guard();
    set_scripts(vec![vec![Yield, Yield, SetInt(1), Ret]]);
    let mut e = env();
    let id = e.root(0);
    let mut calls = 0;
    while matches!(e.outcome(id), RootTaskOutcome::Pending) {
        let s = e.run_one();
        calls += 1;
        assert!(calls < 10, "driver never finished: {s:?}");
    }
    assert_eq!(e.returned_int(id), 1);
}

#[test]
fn stack_exhaustion_exactly_at_the_limit() {
    let _guard = test_guard();
    StacklessConfig {
        task_stack_size: Some(16 * 1024),
        ..StacklessConfig::default()
    }
    .apply();
    set_scripts(vec![vec![SetInt(i64::MIN), Recurse(0), AddInt(1), Ret]]);
    let mut e = env();
    RECURSE_DEPTH.store(255, Ordering::Relaxed);
    let fits = e.root(0);
    e.run();
    assert_eq!(e.returned_int(fits), 256, "256 frames should fit exactly");
    RECURSE_DEPTH.store(256, Ordering::Relaxed);
    let over = e.root(0);
    e.run();
    assert!(e.threw(over), "257 frames should overflow");
}

/// Runs `[recurse to depth 0, +1]` as the root task, or as a child it awaits,
/// and returns how many frames it made, or `None` if it overflowed.
fn recurse(depth: u64, in_child: bool) -> Option<i64> {
    set_scripts(vec![
        vec![SetInt(i64::MIN), Recurse(0), AddInt(1), Ret],
        vec![Spawn(0), AwaitAux, Ret],
    ]);
    let mut e = env();
    RECURSE_DEPTH.store(depth, Ordering::Relaxed);
    let id = e.root(usize::from(in_child));
    e.run();
    let RootTaskOutcome::Threw { value, .. } = e.outcome(id) else {
        return Some(e.returned_int(id));
    };
    let overflow = e
        .worker
        .runtime()
        .resolve_or_synth_well_known(bex2_abi::WellKnownClass::StackOverflow);
    let thrown = value.as_ptr().expect("a thrown instance");
    // SAFETY: a panic is an instance, and nothing collected since it was thrown.
    let thrown = unsafe { thrown.cast::<bex2_heap_types::InstanceObject>().as_ref() };
    assert!(*thrown.class() == overflow, "not a StackOverflow");
    None
}

#[test]
fn stacks_grow_to_the_same_sizes_as_native_ones() {
    const ROOT_FRAMES: u64 = MAIN_STACK_USABLE as u64 / FRAME as u64;
    const CHILD_FRAMES: u64 = DEFAULT_TASK_STACK_USABLE as u64 / FRAME as u64;
    let _guard = test_guard();
    assert_eq!(recurse(ROOT_FRAMES - 1, false), Some(ROOT_FRAMES as i64));
    assert_eq!(recurse(ROOT_FRAMES, false), None);
    assert_eq!(recurse(CHILD_FRAMES - 1, true), Some(CHILD_FRAMES as i64));
    assert_eq!(recurse(CHILD_FRAMES, true), None);
}

/// The initializer of a package gets the stack of a root task, although it is a child.
#[test]
fn package_init_can_recurse_as_deep_as_a_root_task() {
    const ROOT_FRAMES: u64 = MAIN_STACK_USABLE as u64 / FRAME as u64;
    let _guard = test_guard();
    for (depth, fits) in [(ROOT_FRAMES - 1, true), (ROOT_FRAMES, false)] {
        set_scripts(vec![
            vec![StartInit(1), Yield, Ret],
            vec![SetInt(i64::MIN), Recurse(1), Ret],
        ]);
        let mut e = env();
        RECURSE_DEPTH.store(depth, Ordering::Relaxed);
        e.root(0);
        e.run();
        let returned = matches!(init_outcome(&e), Some(PackageInitOutcome::Returned));
        assert_eq!(returned, fits, "{depth} calls deep");
    }
}

#[test]
fn values_in_a_moved_stack_survive_collections() {
    let _guard = test_guard();
    // 6,000 frames of 64 bytes need more than the initial 256 KiB. Every frame
    // collects on its way back, while its callers are on the grown stack.
    set_scripts(vec![
        vec![
            AllocStr("outer"),
            CallKeep(1),
            CheckStr("outer"),
            SetInt(1),
            Ret,
        ],
        vec![SetInt(i64::MIN), Recurse(1), Minor, Ret],
    ]);
    let mut e = env();
    RECURSE_DEPTH.store(6_000, Ordering::Relaxed);
    let id = e.root(0);
    e.run();
    assert_eq!(e.returned_int(id), 1);
}

#[test]
fn no_memory_for_a_larger_stack_is_a_stack_overflow() {
    let _guard = test_guard();
    REFUSED_STACK_SIZE.store(512 * 1024, Ordering::SeqCst);
    let refused = recurse(6_000, false);
    REFUSED_STACK_SIZE.store(usize::MAX, Ordering::SeqCst);
    assert_eq!(refused, None);
    assert_eq!(recurse(6_000, false), Some(6_001));
}

#[test]
fn stack_reused_after_overflow_and_cancellation_is_not_rescanned() {
    let _guard = test_guard();
    StacklessConfig {
        task_stack_size: Some(16 * 1024),
        ..StacklessConfig::default()
    }
    .apply();
    set_scripts(vec![
        vec![SetInt(i64::MIN), Recurse(0), AddInt(1), Ret],
        vec![
            AllocStr("survivor"),
            Yield,
            Minor,
            Minor,
            Major,
            Yield,
            CheckStr("survivor"),
            SetInt(1),
            Ret,
        ],
    ]);
    let mut e = env();
    RECURSE_DEPTH.store(10_000, Ordering::Relaxed);
    let over = e.root(0);
    e.run();
    assert!(e.threw(over));
    let ids: Vec<_> = (0..20).map(|_| e.root(1)).collect();
    e.run();
    for id in ids {
        assert_eq!(e.returned_int(id), 1);
    }
}

#[test]
fn stack_size_change_between_tasks() {
    let _guard = test_guard();
    StacklessConfig {
        task_stack_size: Some(16 * 1024),
        ..StacklessConfig::default()
    }
    .apply();
    set_scripts(vec![vec![SetInt(i64::MIN), Recurse(0), AddInt(1), Ret]]);
    let mut e = env();
    RECURSE_DEPTH.store(100, Ordering::Relaxed);
    let a = e.root(0);
    e.run();
    assert_eq!(e.returned_int(a), 101);
    StacklessConfig {
        task_stack_size: Some(64 * 1024),
        ..StacklessConfig::default()
    }
    .apply();
    RECURSE_DEPTH.store(800, Ordering::Relaxed);
    let b = e.root(0);
    e.run();
    assert_eq!(e.returned_int(b), 801);
}

#[test]
fn root_tasks_do_not_hold_a_stack_before_they_run() {
    // WASM_BACKEND.md: task stacks are allocated on first use and pooled. An
    // embedder that starts many calls before running the driver must not
    // need a stack per call up front.
    // Smaller than the size every task would start with otherwise.
    const SIZE: usize = 128 * 1024;
    let _guard = test_guard();
    STACK_PROBE_SIZE.store(SIZE, Ordering::SeqCst);
    StacklessConfig {
        task_stack_size: Some(SIZE),
        ..StacklessConfig::default()
    }
    .apply();
    set_scripts(vec![vec![SetInt(1), Ret]]);
    let mut e = env();
    let ids: Vec<_> = (0..100).map(|_| e.root(0)).collect();
    e.run();
    for id in ids {
        assert_eq!(e.returned_int(id), 1);
    }
    let peak = PEAK_STACKS.load(Ordering::SeqCst);
    assert!(
        peak <= 2,
        "{peak} task stacks were live at once for 100 roots that never suspend"
    );
}

#[test]
fn objects_only_in_suspended_frames_survive_minor_and_major_collections() {
    let _guard = test_guard();
    set_scripts(vec![
        vec![AllocStr("level0"), Call(1), Ret],
        vec![AllocStr("level1"), CallKeep(2), CheckStr("level1"), Ret],
        vec![
            AllocStr("level2"),
            Yield,
            CheckStr("level2"),
            Yield,
            CheckStr("level2"),
            Ret,
        ],
    ]);
    let mut e = env();
    let ids: Vec<_> = (0..10).map(|_| e.root(0)).collect();
    for _ in 0..10 {
        e.run_one();
    }
    for _ in 0..4 {
        let _ = e.worker.collect_minor(0);
    }
    for i in 0..10_000 {
        let _ = e.worker.alloc_string_val(&format!("garbage {i}"));
    }
    let _ = e.worker.collect_major(0);
    for _ in 0..3 {
        let _ = e.worker.collect_minor(0);
    }
    e.run();
    for id in ids {
        match e.outcome(id) {
            RootTaskOutcome::Returned(v) => {
                assert_eq!(unsafe { read_string_str(v) }, Some("level1"));
            }
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn promoted_then_resumed_then_new_young_object_in_old_frame() {
    let _guard = test_guard();
    set_scripts(vec![
        vec![Call(1), Ret],
        vec![
            AllocStr("old"),
            Yield,
            Minor,
            Minor,
            Minor,
            AllocStr("young"),
            CallKeep(2),
            CheckStr("young"),
            Ret,
        ],
        vec![Yield, Ret],
    ]);
    let mut e = env();
    let id = e.root(0);
    e.run_one();
    let _ = e.worker.collect_minor(0);
    let _ = e.worker.collect_minor(0);
    let _ = e.worker.collect_minor(0);
    e.run_one();
    for _ in 0..4 {
        for i in 0..2_000 {
            let _ = e.worker.alloc_string_val(&format!("garbage {i}"));
        }
        let _ = e.worker.collect_minor(0);
    }
    e.run();
    match e.outcome(id) {
        RootTaskOutcome::Returned(v) => assert_eq!(unsafe { read_string_str(v) }, Some("young")),
        other => panic!("{other:?}"),
    }
}

#[test]
fn value_only_in_resume_value_survives_collection() {
    let _guard = test_guard();
    set_scripts(vec![
        vec![Spawn(1), AwaitAux, Ret],
        vec![Yield, AllocStr("delivered"), Ret],
    ]);
    let mut e = env();
    let id = e.root(0);
    for _ in 0..6 {
        e.run_one();
        for i in 0..1_000 {
            let _ = e.worker.alloc_string_val(&format!("garbage {i}"));
        }
        let _ = e.worker.collect_minor(0);
        let _ = e.worker.collect_minor(0);
    }
    e.run();
    match e.outcome(id) {
        RootTaskOutcome::Returned(v) => {
            assert_eq!(unsafe { read_string_str(v) }, Some("delivered"));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn root_outcome_survives_collections_until_taken() {
    let _guard = test_guard();
    set_scripts(vec![vec![AllocStr("result"), Ret]]);
    let mut e = env();
    let id = e.root(0);
    e.run();
    for _ in 0..3 {
        let _ = e.worker.collect_minor(0);
    }
    let _ = e.worker.collect_major(0);
    match e.outcome(id) {
        RootTaskOutcome::Returned(v) => assert_eq!(unsafe { read_string_str(v) }, Some("result")),
        other => panic!("{other:?}"),
    }
    match e.sched.take_root_outcome(id) {
        Some(RootTaskOutcome::Returned(v)) => {
            assert_eq!(unsafe { read_string_str(v) }, Some("result"));
        }
        other => panic!("{other:?}"),
    }
    assert!(e.sched.take_root_outcome(id).is_none());
    assert!(matches!(e.outcome(id), RootTaskOutcome::Pending));
}

#[test]
fn collections_inside_running_frames_at_depth() {
    let _guard = test_guard();
    set_scripts(vec![
        vec![AllocStr("a"), Call(1), Ret],
        vec![
            AllocStr("b"),
            Minor,
            CallKeep(2),
            CheckStr("b"),
            Major,
            CheckStr("b"),
            Ret,
        ],
        vec![
            AllocStr("c"),
            Minor,
            Minor,
            Yield,
            Minor,
            CheckStr("c"),
            Ret,
        ],
    ]);
    let mut e = env();
    let id = e.root(0);
    e.run();
    match e.outcome(id) {
        RootTaskOutcome::Returned(v) => assert_eq!(unsafe { read_string_str(v) }, Some("b")),
        other => panic!("{other:?}"),
    }
}

#[test]
fn sleep_zero_tight_loop_preempts_across_continue_same_task() {
    let _guard = test_guard();
    FAKE_NOW.store(1_000, Ordering::SeqCst);
    set_monotonic_clock(fake_clock);
    StacklessConfig {
        fuel: 4,
        time_slice_ns: u64::MAX,
        ..StacklessConfig::default()
    }
    .apply();
    set_scripts(vec![vec![
        SetInt(20),
        Sleep(0),
        LoopWhile(1),
        SetInt(99),
        Ret,
    ]]);
    let mut e = env();
    let id = e.root(0);
    let first = e.run_one();
    assert_eq!(
        first,
        DriverStatus::Yielded,
        "Sleep(0) tight loop must yield back to host budget once fuel expires"
    );
    assert!(matches!(e.outcome(id), RootTaskOutcome::Pending));
    assert_eq!(e.run(), idle());
    assert_eq!(e.returned_int(id), 99);
}

#[test]
fn resumed_value_cleared_when_re_suspending() {
    let _guard = test_guard();
    set_scripts(vec![
        vec![CallKeep(1), Sleep(100_000), SetInt(7), Ret],
        vec![Yield, AllocStr("discarded"), Ret],
    ]);
    FAKE_NOW.store(1_000, Ordering::SeqCst);
    set_monotonic_clock(fake_clock);
    let mut e = env();
    let id = e.root(0);
    let status = e.run();
    assert!(matches!(
        status,
        DriverStatus::Idle {
            next_deadline_ns: Some(_)
        }
    ));
    assert!(
        e.worker.resume_value().is_null(),
        "worker.resume_value must be cleared when a resumed frame suspends again"
    );
    FAKE_NOW.store(200_000, Ordering::SeqCst);
    assert_eq!(e.run(), idle());
    assert_eq!(e.returned_int(id), 7);
}

unsafe extern "C" fn count_call(ctx: *mut c_void) {
    unsafe { &*ctx.cast::<AtomicU64>() }.fetch_add(1, Ordering::SeqCst);
}

/// A timer armed outside the driver, for example from a host callback, fires on
/// the first tick after its deadline.
#[test]
fn timer_armed_outside_the_driver_fires() {
    static FIRED: AtomicU64 = AtomicU64::new(0);
    let _guard = test_guard();
    FAKE_NOW.store(1_000, Ordering::SeqCst);
    set_monotonic_clock(fake_clock);
    let mut e = env();
    let counter = ptr::from_ref(&FIRED).cast_mut().cast();
    e.sched
        .arm_native_timer_cancellable(2_000, count_call, counter);
    assert_eq!(
        e.run(),
        DriverStatus::Idle {
            next_deadline_ns: Some(2_000)
        }
    );
    assert_eq!(FIRED.load(Ordering::SeqCst), 0);
    FAKE_NOW.store(5_000, Ordering::SeqCst);
    assert_eq!(e.run(), idle());
    assert_eq!(FIRED.load(Ordering::SeqCst), 1);
}

/// Runs a script that repeats `op` 300,000 times under a clock that never
/// advances. A tick with a time budget must still return to the host.
fn tick_ends_with_frozen_clock(op: Op) {
    let _guard = test_guard();
    FAKE_NOW.store(9_000_000, Ordering::SeqCst);
    set_monotonic_clock(fake_clock);
    StacklessConfig {
        max_tick_polls: 3,
        max_turn_polls: 2,
        ..StacklessConfig::default()
    }
    .apply();
    set_scripts(vec![vec![
        SetInt(300_000),
        op,
        LoopWhile(1),
        SetInt(77),
        Ret,
    ]]);
    let mut e = env();
    let id = e.root(0);
    let mut ticks = 0;
    while e.sched.run_until_idle(&mut e.worker, Some(1_000_000)) == DriverStatus::Yielded {
        ticks += 1;
    }
    assert!(ticks > 1, "300,000 turns ran in {ticks} yielding ticks");
    assert_eq!(e.returned_int(id), 77);
}

#[test]
fn yield_loop_returns_to_the_host_with_a_frozen_clock() {
    tick_ends_with_frozen_clock(Yield);
}

#[test]
fn zero_sleep_loop_returns_to_the_host_with_a_frozen_clock() {
    tick_ends_with_frozen_clock(Sleep(0));
}

/// An external runtime that always has more work must not keep the tick from
/// returning.
#[test]
fn endless_pump_returns_to_the_host_with_a_frozen_clock() {
    static PUMPS: AtomicU64 = AtomicU64::new(0);
    unsafe extern "C" fn busy_pump() -> u8 {
        // Gives up in the end, so that the test fails instead of hanging.
        if PUMPS.fetch_add(1, Ordering::SeqCst) < 3_000_000 {
            2
        } else {
            0
        }
    }
    let _guard = test_guard();
    FAKE_NOW.store(9_000_000, Ordering::SeqCst);
    set_monotonic_clock(fake_clock);
    let mut e = env();
    unsafe { bex2_scheduler::register_external_pump(busy_pump) };
    for budget in [0, 1_000_000] {
        PUMPS.store(0, Ordering::SeqCst);
        let status = e.sched.run_until_idle(&mut e.worker, Some(budget));
        PUMPS.store(u64::MAX / 2, Ordering::SeqCst);
        assert_eq!(status, DriverStatus::Yielded, "budget {budget}");
    }
}

/// I/O completions run in the order the poller reports them.
#[test]
fn io_completions_run_in_the_order_reported() {
    use bex2_scheduler::{
        IoPollerOps, IoWakeCallbackFn, RunItem, baml_rt_nf_waker_clone,
        internals::NativeFutureTask, register_io_poller_raw,
    };

    static READY: Mutex<Vec<usize>> = Mutex::new(Vec::new());

    unsafe extern "C" fn poll_nonblocking(
        _state: *mut c_void,
        cb: IoWakeCallbackFn,
        ctx: *mut c_void,
    ) -> usize {
        let ready = std::mem::take(&mut *READY.lock().unwrap());
        for &item in &ready {
            unsafe { cb(ctx, item as *mut u8, 0, ptr::null()) };
        }
        ready.len()
    }
    unsafe extern "C" fn poll_blocking(
        _state: *mut c_void,
        _waker: *mut c_void,
        _timeout_ns: u64,
        _cb: IoWakeCallbackFn,
        _ctx: *mut c_void,
    ) -> usize {
        0
    }
    unsafe extern "C" fn waker_new(_state: *mut c_void) -> *mut c_void {
        ptr::null_mut()
    }
    unsafe extern "C" fn ignore_waker(_waker: *mut c_void) {}
    unsafe extern "C" fn has_waiters(_state: *mut c_void) -> u8 {
        u8::from(!READY.lock().unwrap().is_empty())
    }
    static POLLER: IoPollerOps = IoPollerOps {
        poll_nonblocking,
        poll_blocking,
        waker_new,
        waker_free: ignore_waker,
        wake: ignore_waker,
        has_waiters,
    };

    let _guard = test_guard();
    let mut e = env();
    // Futures that wait on their first poll and log on their second.
    let items: Vec<usize> = (1..=3)
        .map(|n| {
            let mut polled = false;
            let handle = e
                .sched
                .spawn_native_future(std::future::poll_fn(move |_cx| {
                    if !std::mem::replace(&mut polled, true) {
                        return std::task::Poll::Pending;
                    }
                    LOG.lock().unwrap().push(n);
                    std::task::Poll::Ready(())
                }));
            // The run queue owns a reference to each item in it.
            let task = unsafe { baml_rt_nf_waker_clone(handle.into_raw()) };
            RunItem::from_native_future(task.cast_mut().cast::<NativeFutureTask>()).into_raw()
                as usize
        })
        .collect();
    assert_eq!(e.run(), idle());
    assert!(log().is_empty());

    *READY.lock().unwrap() = items;
    assert!(unsafe { register_io_poller_raw(&raw const POLLER, ptr::null_mut()) });
    assert_eq!(e.run(), idle());
    assert_eq!(log(), vec![1, 2, 3]);
}

#[test]
fn a_collection_in_a_resumed_async_poll_scans_the_polled_task() {
    use bex2_scheduler::{
        BexTask, NATIVE_ASYNC_DONE, NATIVE_ASYNC_WAIT, NativeAsyncOps, register_native_async_ops,
    };

    static WAITER: Mutex<Option<(usize, u32)>> = Mutex::new(None);

    // Waits on the first poll and collects on the second.
    unsafe extern "C" fn poll(worker: *mut OSWorker, _: *mut c_void, _: *mut Value) -> u64 {
        let worker = unsafe { &mut *worker };
        let task = worker.ext.current_task.get().cast::<BexTask>();
        let mut waiter = WAITER.lock().unwrap();
        if waiter.is_none() {
            let generation = unsafe { (*task).generation(Ordering::SeqCst) };
            *waiter = Some((task as usize, generation));
            return NATIVE_ASYNC_WAIT;
        }
        let _ = worker.collect_minor(0);
        NATIVE_ASYNC_DONE
    }
    unsafe extern "C" fn drop_op(_: *mut OSWorker, _: *mut c_void) {}
    static OPS: NativeAsyncOps = NativeAsyncOps { poll, drop_op };

    let _guard = test_guard();
    unsafe { register_native_async_ops(&raw const OPS) };
    set_scripts(vec![
        vec![
            Op::AllocStr("held over the poll"),
            Op::AsyncWait,
            Op::CheckStr("held over the poll"),
            Op::Log(1),
            Op::Ret,
        ],
        vec![Op::Call(2), Op::Ret],
        vec![Op::Yield, Op::Ret],
    ]);
    let mut e = env();
    // The tasks that run last have their stacks on both sides of the waiting task's.
    e.root(1);
    e.root(0);
    e.root(1);
    e.run();
    assert!(log().is_empty());

    let (task, generation) = WAITER.lock().unwrap().expect("the operation was polled");
    unsafe {
        e.sched
            .wake_gate()
            .wake_task_from_io(task as *mut BexTask, generation);
    }
    e.run();
    assert_eq!(log(), vec![1]);
}

fn init_outcome(e: &Env) -> Option<PackageInitOutcome> {
    let id = INIT.lock().unwrap().unwrap();
    unsafe { e.sched.take_init_outcome(id) }
}

/// A `defer` block compiles to a shielded region that also runs when the task is
/// cancelled. `on_done` comes after it, so that nobody takes the package away earlier.
#[test]
fn cancelled_package_init_runs_its_cleanup_before_on_done() {
    let _guard = test_guard();
    set_monotonic_clock(fake_clock);
    set_scripts(vec![
        vec![StartInit(1), Yield, CancelInit, Log(1), Ret],
        vec![
            Sleep(1_000),
            Catch(-1),
            ShieldEnter,
            Log(2),
            Sleep(10),
            Log(3),
            ShieldExit,
            Throw,
            Ret,
        ],
    ]);
    let mut e = env();
    e.root(0);
    e.run();
    assert_eq!(log(), vec![1, 2], "`on_done` ran while init was running");
    assert!(init_outcome(&e).is_none());
    FAKE_NOW.fetch_add(10, Ordering::SeqCst);
    assert_eq!(e.run(), idle());
    assert_eq!(log(), vec![1, 2, 3, 101]);
    assert!(matches!(
        init_outcome(&e),
        Some(PackageInitOutcome::Threw { .. })
    ));
    assert!(init_outcome(&e).is_none(), "the outcome can be taken once");
}

/// `on_done` is called once however init ends.
#[test]
fn package_init_reports_its_end_once() {
    let _guard = test_guard();
    set_monotonic_clock(fake_clock);
    set_scripts(vec![
        vec![StartInit(1), Yield, Ret],
        vec![Log(1), Ret],
        vec![StartInit(3), Yield, Ret],
        vec![Throw, Ret],
        // Cancelled before it starts.
        vec![StartInit(1), CancelInit, Yield, Ret],
    ]);
    let mut e = env();
    e.root(0);
    e.run();
    assert!(matches!(
        init_outcome(&e),
        Some(PackageInitOutcome::Returned)
    ));
    e.root(2);
    e.run();
    let Some(PackageInitOutcome::Threw { value, .. }) = init_outcome(&e) else {
        panic!("init threw");
    };
    assert!(value.is_panic());
    e.root(4);
    e.run();
    assert!(matches!(
        init_outcome(&e),
        Some(PackageInitOutcome::Cancelled)
    ));
    assert_eq!(log(), vec![1, 101, 103, 101]);
}

/// After `close()`, an abandoned root runs nothing more, its package init cleans up,
/// and tasks that are not cancelled stay queued in order.
#[test]
fn only_cancelled_tasks_run_during_close() {
    let _guard = test_guard();
    set_monotonic_clock(fake_clock);
    set_scripts(vec![
        vec![
            StartInit(1),
            ShieldEnter,
            Sleep(1_000),
            Log(-1),
            ShieldExit,
            Ret,
        ],
        vec![
            Sleep(1_000),
            Catch(-1),
            ShieldEnter,
            Log(1),
            ShieldExit,
            Ret,
        ],
        vec![Log(2), Ret],
        vec![Log(3), Ret],
    ]);
    let mut e = env();
    let abandoned = e.root(0);
    e.run();
    let others = [e.root(2), e.root(3)];
    e.sched.cancel_root_task(abandoned);
    let status = e.sched.run_cancelled_until_idle(&mut e.worker, Some(1_000));
    assert!(matches!(status, DriverStatus::Idle { .. }));
    assert_eq!(log(), vec![1, 101]);
    for id in others {
        assert!(matches!(e.outcome(id), RootTaskOutcome::Pending));
    }
    e.run();
    assert_eq!(log(), vec![1, 101, 2, 3]);
    assert!(e.sched.take_root_outcome(abandoned).is_none());
}

/// Makes the next task that starts fail to get a stack.
fn exhaust_stack_memory() {
    StacklessConfig {
        task_stack_size: Some(1 << 60),
        ..StacklessConfig::default()
    }
    .apply();
}

/// Allocates an unreachable instance of a class whose `cleanup()` hook is `cleanup`.
fn alloc_garbage_with_cleanup(worker: &mut OSWorker, cleanup: CleanupFn) {
    type Method = MapEntry<SharedStr, ThinPtr<RawFunctionObject>>;
    let size = class_alloc_size(0);
    let mut sizer = PackageArenaSizer::new();
    sizer.alloc_value::<PackageObject>();
    sizer.alloc_value::<RawFunctionObject>();
    sizer.alloc_slice::<Method>(1);
    sizer.alloc_unsized_object::<ClassObject>(size);
    let mut builder = PackageArenaBuilder::new(sizer.capacity());
    let package = builder.write_object(PackageObject::new(
        PackageKind::Ordinary,
        SharedStr::from("test"),
        SharedStr::from("0.0.0"),
        builder.arena_ptr(),
        ArenaList::empty(),
        ArenaMap::empty(),
        ArenaMap::empty(),
        ArenaMap::empty(),
        ArenaMap::empty(),
        ArenaMap::empty(),
        ArenaMap::empty(),
        ArenaMap::empty(),
        ArenaMap::empty(),
        ArenaOption::None,
        ArenaOption::None,
    ));
    let entry = NonNull::new(cleanup as *mut u8).unwrap();
    let hook = builder.write_object(RawFunctionObject::new(
        CalleeLayout::EMPTY,
        unsafe { EntryPoint::from_ptr(entry) },
        FunctionIdentity::Init,
        package,
        None,
        None,
        ArenaList::empty(),
        ArenaList::empty(),
        None,
        ArenaList::empty(),
        0,
        0,
        false,
    ));
    let methods = builder.write_map([(SharedStr::from("cleanup"), hook)].into_iter());
    let raw = builder.reserve_unsized_slot(size).as_ptr();
    let class = ptr::slice_from_raw_parts_mut(raw.cast::<TombstoneObject>(), 0) as *mut ClassObject;
    unsafe {
        write_header(raw, ObjectLayout::Class);
        (&raw mut (*class).field_count).write(0);
        (&raw mut (*class).type_args).write(0);
        (&raw mut (*class).kind).write(ClassKind::empty());
        (&raw mut (*class).type_tag).write(TypeTag::from_raw(700));
        (&raw mut (*class).name).write(SharedStr::from("Resource"));
        (&raw mut (*class).package).write(None);
        (&raw mut (*class).namespace_path).write(None);
        (&raw mut (*class).docstring).write(None);
        (&raw mut (*class).methods).write(methods);
        (&raw mut (*class).cleanup).write(Some(0).into());
        (&raw mut (*class).tags).write(ArenaList::empty());
        (&raw mut (*class).rust_payload).write(RustPayloadKind::None);
        let class = ThinPtr::<ClassObject>::from_addr(NonNull::new_unchecked(raw.cast()));
        builder.register_object_drop(class.cast::<Object>());
        worker
            .runtime()
            .heap
            .register_owned_arena(builder.finish(), None);
        worker.alloc_instance_val(class);
    }
}

/// The caller of `baml.sys.collect_garbage()` waits for finalizers. If there is no
/// memory for the stack they run on, they run later.
#[test]
fn finalizers_run_once_there_is_memory_for_their_stack() {
    static CLEANED_UP: AtomicU64 = AtomicU64::new(0);
    unsafe extern "C" fn clean_up(_worker: *mut c_void, _instance: *mut u8) {
        CLEANED_UP.fetch_add(1, Ordering::SeqCst);
    }
    let _guard = test_guard();
    FAKE_NOW.store(1_000, Ordering::SeqCst);
    set_monotonic_clock(fake_clock);
    set_scripts(vec![vec![Yield, CollectGarbage, Log(1), Ret]]);
    let mut e = env();
    alloc_garbage_with_cleanup(&mut e.worker, clean_up);
    e.root(0);
    // The root starts while there is memory, and collects when there is none.
    e.run_one();
    exhaust_stack_memory();
    for _ in 0..3 {
        let DriverStatus::Idle {
            next_deadline_ns: Some(retry),
        } = e.run()
        else {
            panic!("no retry is scheduled");
        };
        assert_eq!((CLEANED_UP.load(Ordering::SeqCst), log()), (0, vec![]));
        FAKE_NOW.store(retry, Ordering::SeqCst);
    }
    StacklessConfig::default().apply();
    assert_eq!(e.run(), idle());
    assert_eq!((CLEANED_UP.load(Ordering::SeqCst), log()), (1, vec![1]));
}

/// Running out of stacks is an exception that programs can catch, a panic object
/// with a context, whether the task is a root or was spawned.
#[test]
fn a_task_without_a_stack_ends_with_a_panic() {
    let _guard = test_guard();
    set_scripts(vec![
        vec![Yield, Spawn(1), AwaitAux, Ret],
        vec![Log(1), Ret],
    ]);
    let mut e = env();
    let parent = e.root(0);
    e.run_one();
    let root = e.root(1);
    exhaust_stack_memory();
    assert_eq!(e.run(), idle());
    for id in [parent, root] {
        let RootTaskOutcome::Threw { value, context } = e.outcome(id) else {
            panic!("{:?}", e.outcome(id));
        };
        assert!(value.is_panic());
        assert!(!context.is_null());
    }
    assert!(log().is_empty());
}

/// Detaching must not turn the next call into a stack overflow error.
#[test]
fn a_detached_scheduler_still_runs_calls() {
    let _guard = test_guard();
    set_scripts(vec![vec![Call(1), Ret], vec![SetInt(7), Ret]]);
    let mut e = env();
    e.sched.detach();
    let id = e.root(0);
    assert_eq!(e.run(), idle());
    assert_eq!(e.returned_int(id), 7);
}
