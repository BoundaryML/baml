//! Adversarial tests of the stackless execution model, run natively with
//! `RUSTFLAGS="--cfg baml_stackless"`.
//!
//! The "compiled" code here is one interpreter, `f_script`, that follows the
//! frame protocol of `WASM_BACKEND.md` ("Linear-memory frames", "Suspension")
//! and runs a small script of operations. Every operation that calls the
//! runtime or another script is a site; the frame records the script and the
//! index of the operation in progress, so a resumed frame knows where to land.
//!
//! Frame layout (64 bytes):
//!
//! | Offset | Contents |
//! |---|---|
//! | 0 | site id |
//! | 8 | index of the current operation (scalar) |
//! | 16 | `acc`: a `Value` reference slot |
//! | 32 | `aux`: a `Value` reference slot |
//! | 48 | script id (scalar) |
//! | 56 | raw pointer slot: the address of the last string allocated into `acc` |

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

use bex2_abi::{OSWorker, RtPanic, TrampolineFn, value_to_parts};
use bex2_heap::{
    FrameSlot, SiteDesc, SlotKind, StackMaps, encode_site_table, read_string_str,
    register_module_sites, set_monotonic_clock,
};
use bex2_heap_types::{CalleeLayout, EntryPoint, Value};
use bex2_scheduler::{
    DEFAULT_TASK_STACK_USABLE, DriverStatus, MAIN_STACK_USABLE, RootTaskId, RootTaskOutcome,
    Scheduler, StacklessConfig, baml_rt_await_slow, baml_rt_future_cancel, baml_rt_shield_enter,
    baml_rt_shield_exit, baml_rt_sleep, baml_rt_spawn_closure_typed, baml_rt_stack_suspend,
    baml_rt_yield,
    stackless::{active_worker, safepoint_or_overflow, safepoint_poll, set_resume_dispatch},
};

// ============================================================================
// Allocation counter (for task stack accounting)
// ============================================================================

/// Counts live allocations of exactly `STACK_PROBE_SIZE` bytes with 16-byte
/// alignment, which is how task stacks are allocated.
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

// ============================================================================
// Scripts
// ============================================================================

#[derive(Clone, Copy, Debug)]
enum Op {
    /// `baml_rt_yield`.
    Yield,
    /// `baml_rt_sleep(ns)`; `acc` is untouched.
    Sleep(i64),
    /// Calls script `n` (a new frame); `acc` = its result.
    Call(usize),
    /// Calls script `n` and discards its result.
    CallKeep(usize),
    /// Raises a panic on the worker.
    Throw,
    /// If an exception is pending, clears it and sets `acc = int(n)`.
    Catch(i64),
    /// Spawns script `n` as a child task; `aux` = its future.
    Spawn(usize),
    /// Awaits the future in `aux`; `acc` = its value.
    AwaitAux,
    /// Same as `AwaitAux`, shielded.
    AwaitAuxShielded,
    /// Cancels the future in `aux`.
    CancelAux,
    /// `acc` = a new string; the raw slot = its address.
    AllocStr(&'static str),
    /// Asserts that `acc` is the string and the raw slot is its address.
    CheckStr(&'static str),
    /// Moves `acc` to `aux`.
    AccToAux,
    /// Minor collection.
    Minor,
    /// Major collection.
    Major,
    /// `acc = int(n)`.
    SetInt(i64),
    /// `acc = int(acc + n)`.
    AddInt(i64),
    /// Appends `n` to `LOG`.
    Log(i64),
    /// Appends `acc` (an int) to `LOG`.
    LogAcc,
    /// `baml_rt_shield_enter` / `baml_rt_shield_exit`.
    ShieldEnter,
    ShieldExit,
    /// Back-edge fuel poll: spends one unit of fuel and yields if asked.
    Poll,
    /// Jumps back to operation `target` while `acc` (an int) is positive,
    /// decrementing it.
    LoopWhile(usize),
    /// Calls script `n` recursively `acc` times (depth from `acc`).
    Recurse(usize),
    /// Returns `acc`.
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

// ============================================================================
// Harness
// ============================================================================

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

/// Marks `my` as the current frame at the interpreter's one site.
unsafe fn at_site(my: usize) {
    unsafe { ptr::write(my as *mut u32, SITE) };
    w().set_top_fp(my);
}

/// Program counter of a frame suspended by its stack check.
const PC_ENTRY: i64 = -1;

static FRAMES_ENTERED: AtomicU64 = AtomicU64::new(0);

/// Runs (or, with the low bit of `fp` set, resumes) a script frame. Returns
/// `acc` at `Ret`, or `NULL` when suspending or propagating an exception.
unsafe fn f_script(fp: usize, script: usize) -> Value {
    let resume = fp & 1 != 0;
    let fp = fp & !1;
    let my;
    if resume {
        my = fp;
        // Landing: deliver the result of the operation in progress.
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
                Op::Yield | Op::Sleep(_) | Op::Poll | Op::CallKeep(_) => {}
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
                    // The callee reads its depth from its own `acc`, which
                    // starts as NULL; pass it through a global instead.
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
            Op::Ret => return unsafe { *slot_val(my, ACC) },
        }
        unsafe { *slot_i64(my, PC) = next as i64 };
    }
}

static RECURSE_DEPTH: AtomicU64 = AtomicU64::new(u64::MAX);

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

// ============================================================================
// Frames, exceptions, and resume order
// ============================================================================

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
    // 0: calls 1 and catches; 1: calls 2; 2: yields, throws.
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
    // Frame 0 catches an exception from a suspended callee, then suspends
    // again itself; the exception must not be redelivered.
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
    // Many tasks, each suspended 20 frames deep, interleaved.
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

// ============================================================================
// Spawn, await, cancel
// ============================================================================

#[test]
fn await_future_already_completed() {
    let _guard = test_guard();
    // The child completes before the parent awaits it.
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
    // Child: three frames deep, sleeping. Its frames must unwind with the
    // cancellation and never run past the sleep.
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
    // The child yields (it is requeued, runnable) and is cancelled before it
    // runs again.
    set_scripts(vec![
        vec![Spawn(1), Yield, CancelAux, AwaitAux, Catch(-1), Ret],
        vec![Yield, Yield, Log(1), SetInt(1), Ret],
    ]);
    let mut e = env();
    let id = e.root(0);
    e.run();
    let r = e.returned_int(id);
    // Cancelling at a yield either unwinds the child (-1) or, if yields are
    // not cancellation points, lets it finish (1). It must not hang or crash.
    assert!(r == -1 || r == 1, "unexpected result {r}");
}

#[test]
fn shielded_sleep_ignores_cancellation_then_unshielded_await_sees_it() {
    let _guard = test_guard();
    set_monotonic_clock(fake_clock);
    set_scripts(vec![
        vec![Spawn(1), Yield, CancelAux, AwaitAux, Catch(-1), Ret],
        // Child: shield, sleep 0, unshield, log, yield (cancellation point).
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
    // 0: acc = 300; loop { spawn 1; await } while acc > 0.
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

// ============================================================================
// Timers
// ============================================================================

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
    // Zero and negative delays complete without the clock advancing.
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
    // The `i64::MAX` sleep is still pending, with a deadline that did not
    // wrap around into the past.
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

// ============================================================================
// Fuel and time slices
// ============================================================================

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
    // Loop: log id, poll; 4 iterations.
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
    // A host clock may legitimately read 0 (for example `performance.now()`
    // at start-up, or a test clock). A zero time slice must still make the
    // fuel poll yield.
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
        time_slice_ns: 10_000_000, // 10 ms — never reached because clock is frozen!
        max_turn_polls: 2,
        max_tick_polls: 0,
        ..StacklessConfig::default()
    }
    .apply();
    // Two tasks each polling 4 times: with a frozen clock and max_turn_polls=2,
    // task 0 must yield after 2 polls so task 1 interleaves before task 0 finishes.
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
    // One long-running task polling 10 times; host gives a 50 ms budget that
    // never expires on the frozen clock, so `max_tick_polls = 3` must yield.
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
        time_slice_ns: 10_000_000, // never reached because clock is frozen
        max_turn_polls: 2,
        max_tick_polls: 0,
        ..StacklessConfig::default()
    }
    .apply();
    // Each `Sleep(0)` triggers `ContinueSameTask` within the same `TaskTurn`,
    // decrementing `fuel` from 2 to 1 without exhausting it, while the next
    // `Poll` reaches `baml_rt_safepoint_poll` (refilling `fuel` to 2).
    // Preserving `turn_polls` across continuations ensures task 0 still yields
    // on its 2nd safepoint poll so task 1 interleaves before task 0 completes.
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

// ============================================================================
// Task stacks
// ============================================================================

#[test]
fn stack_exhaustion_exactly_at_the_limit() {
    let _guard = test_guard();
    // With a 16 KiB stack and 64-byte frames, 256 frames fit exactly; the
    // 257th overflows.
    StacklessConfig {
        task_stack_size: Some(16 * 1024),
        ..StacklessConfig::default()
    }
    .apply();
    set_scripts(vec![
        // Root: depth from RECURSE_DEPTH.
        vec![SetInt(i64::MIN), Recurse(0), AddInt(1), Ret],
    ]);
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
    let _guard = test_guard();
    const ROOT_FRAMES: u64 = MAIN_STACK_USABLE as u64 / FRAME as u64;
    const CHILD_FRAMES: u64 = DEFAULT_TASK_STACK_USABLE as u64 / FRAME as u64;
    assert_eq!(recurse(ROOT_FRAMES - 1, false), Some(ROOT_FRAMES as i64));
    assert_eq!(recurse(ROOT_FRAMES, false), None);
    assert_eq!(recurse(CHILD_FRAMES - 1, true), Some(CHILD_FRAMES as i64));
    assert_eq!(recurse(CHILD_FRAMES, true), None);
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
        // A task that keeps a string in its frame across a yield and checks it.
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

// ============================================================================
// Collector with suspended frames
// ============================================================================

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
    // Run every task to its first yield.
    for _ in 0..10 {
        e.run_one();
    }
    for _ in 0..4 {
        let _ = e.worker.collect_minor(0);
    }
    // Allocate garbage so the nursery cycles.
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
    // Frame 1 holds a string that is promoted by two minor collections while
    // the task is suspended. The task then resumes, allocates a new young
    // string into the same frame (an older frame than the running top frame
    // at the next suspension), suspends again, and more minor collections
    // run. The young string must be found.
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
    // Resume: runs to the yield in script 2.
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
    // The child returns a fresh string; the parent is parked on its future.
    // Between delivery and resumption only the task's resume value holds it.
    set_scripts(vec![
        vec![Spawn(1), AwaitAux, Ret],
        vec![Yield, AllocStr("delivered"), Ret],
    ]);
    let mut e = env();
    let id = e.root(0);
    // Root runs to its await; child runs to its yield; child completes and
    // wakes the root. Stop after each item and collect.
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
    // 20 iterations of Sleep(0) in a loop; with fuel=4, ContinueSameTask must
    // charge fuel and yield back to the driver after 4 iterations instead of
    // running all 20 iterations in a single unpreempted turn.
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
    // Parent calls child via CallKeep (which ignores child's returned string
    // value), then parks on a Sleep. When the parent suspends again, the
    // idle worker's `resume_value` slot must be cleared (`Value::NULL`) so the
    // discarded string is not kept rooted on the worker.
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
