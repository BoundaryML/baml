//! Tests of the stackless execution model, run natively with
//! `RUSTFLAGS="--cfg baml_stackless"` (see `build.rs`).
//!
//! The "compiled" functions here are hand-written Rust that follows the frame
//! protocol of `WASM_BACKEND.md` ("Linear-memory frames", "Suspension"):
//!
//! - A function is called with its caller's frame pointer `fp`, or with
//!   `my | 1` when the driver resumes it through its resume thunk.
//! - On a normal entry it checks `my = fp - FRAME` against
//!   `worker.stack_limit`, stores the site id at `my` before every call that
//!   can suspend or collect, and sets `worker.top_fp = my` before calling the
//!   runtime.
//! - After every such call it checks the suspending byte and returns at once
//!   if it is set.
//! - In resume mode it dispatches on the site id stored in its frame and loads
//!   the call's result from `worker.resume_value`.
//! - A resume thunk calls the function in resume mode and boxes its result
//!   into `worker.resume_value`.
//!
//! Each test registers the same site table (sites 1..) and a resume
//! dispatcher that maps thunk indexes to the thunks below.

#![cfg(stackless)]
#![allow(
    unsafe_code,
    clippy::cast_ptr_alignment,
    clippy::cast_possible_wrap,
    clippy::missing_safety_doc
)]

use std::{
    ffi::c_void,
    ptr::{self, NonNull},
    sync::{
        Arc, Mutex, Once,
        atomic::{AtomicU64, Ordering},
    },
};

use bex2_abi::{OSWorker, RtPanic, ValueParts, value_to_parts};
use bex2_heap::{
    FrameSlot, SiteDesc, SlotKind, StackMaps, encode_site_table, read_string_str,
    register_module_sites, set_monotonic_clock,
};
use bex2_heap_types::{CalleeLayout, EntryPoint, Value};
use bex2_scheduler::{
    DriverStatus, RootTaskId, RootTaskOutcome, Scheduler, StacklessConfig, baml_rt_await_slow,
    baml_rt_future_cancel, baml_rt_sleep, baml_rt_spawn_closure_typed, baml_rt_yield,
    stackless::{active_worker, safepoint_or_overflow, safepoint_poll, set_resume_dispatch},
};

// ============================================================================
// Harness
// ============================================================================

// Site ids (the module's site base is 1).
const S_YT_A: u32 = 1;
const S_YT_B: u32 = 2;
const S_LEAF: u32 = 3;
const S_MID: u32 = 4;
const S_TOP: u32 = 5;
const S_THROW: u32 = 6;
const S_CATCH: u32 = 7;
const S_SPAWN_AWAIT: u32 = 8;
const S_SLEEP: u32 = 9;
const S_REC: u32 = 10;
const S_LOOP_POLL: u32 = 11;
const S_GC: u32 = 12;

// Resume thunk indexes (0 means "cannot suspend").
const T_YT: u32 = 1;
const T_LEAF: u32 = 2;
const T_MID: u32 = 3;
const T_TOP: u32 = 4;
const T_THROW: u32 = 5;
const T_CATCH: u32 = 6;
const T_SPAWN_AWAIT: u32 = 7;
const T_SLEEP: u32 = 8;
const T_REC: u32 = 9;
const T_LOOP: u32 = 10;
const T_GC: u32 = 11;

const FRAME32: u32 = 32;
const FRAME48: u32 = 48;

fn site_table() -> Vec<SiteDesc> {
    let plain = |thunk| SiteDesc {
        frame_size: FRAME32,
        resume_thunk: thunk,
        slots: vec![],
    };
    let value_at_16 = |thunk| SiteDesc {
        frame_size: FRAME48,
        resume_thunk: thunk,
        slots: vec![FrameSlot {
            offset: 16,
            kind: SlotKind::Value,
        }],
    };
    vec![
        plain(T_YT),                // 1 S_YT_A
        plain(T_YT),                // 2 S_YT_B
        plain(T_LEAF),              // 3 S_LEAF
        plain(T_MID),               // 4 S_MID
        plain(T_TOP),               // 5 S_TOP
        plain(T_THROW),             // 6 S_THROW
        plain(T_CATCH),             // 7 S_CATCH
        value_at_16(T_SPAWN_AWAIT), // 8 S_SPAWN_AWAIT
        plain(T_SLEEP),             // 9 S_SLEEP
        SiteDesc {
            frame_size: 64,
            resume_thunk: T_REC,
            slots: vec![],
        }, // 10 S_REC
        plain(T_LOOP),              // 11 S_LOOP_POLL
        SiteDesc {
            frame_size: FRAME48,
            resume_thunk: T_GC,
            slots: vec![
                FrameSlot {
                    offset: 16,
                    kind: SlotKind::Value,
                },
                FrameSlot {
                    offset: 8,
                    kind: SlotKind::RawPointer,
                },
            ],
        }, // 12 S_GC
    ]
}

type Thunk = unsafe fn(usize);

const THUNKS: [Thunk; 12] = [
    t_none,
    t_yield_twice,
    t_leaf,
    t_mid,
    t_top,
    t_throw,
    t_catch,
    t_spawn_await,
    t_sleep,
    t_rec,
    t_loop,
    t_gc,
];

unsafe fn t_none(_fp: usize) {
    panic!("resumed a site with no thunk");
}

unsafe fn dispatch(thunk: u32, fp: usize) {
    unsafe { THUNKS[thunk as usize](fp | 1) };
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

    fn root(&mut self, boot: bex2_abi::TrampolineFn, arg: i64) -> RootTaskId {
        unsafe {
            self.sched
                .spawn_root_task(boot, vec![Value::int(arg)], vec![])
        }
    }

    fn returned_int(&self, id: RootTaskId) -> i64 {
        match self.sched.root_outcome(id) {
            RootTaskOutcome::Returned(v) => v.as_int().expect("int result"),
            other => panic!("expected a returned int, got {other:?}"),
        }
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

/// Prologue: returns the new frame, or `None` after raising `StackOverflow`.
unsafe fn enter(fp: usize, size: u32) -> Option<usize> {
    let my = fp - size as usize;
    let limit = w().saved_stack_limit() as usize;
    if my < limit {
        safepoint_or_overflow(w());
        return None;
    }
    // Zero the frame like compiled code's prologue does for reference slots.
    unsafe { ptr::write_bytes(my as *mut u8, 0, size as usize) };
    Some(my)
}

unsafe fn set_site(my: usize, site: u32) {
    unsafe { ptr::write(my as *mut u32, site) };
    w().set_top_fp(my);
}

unsafe fn site_of(my: usize) -> u32 {
    unsafe { ptr::read(my as *const u32) }
}

unsafe fn i64_slot(my: usize, off: usize) -> *mut i64 {
    (my + off) as *mut i64
}

unsafe fn value_slot(my: usize, off: usize) -> *mut Value {
    (my + off) as *mut Value
}

/// Splits a raw `fp` argument into the frame and whether this is a resume.
fn mode(fp: usize) -> (usize, bool) {
    (fp & !1, fp & 1 != 0)
}

fn resumed_int() -> i64 {
    w().resume_value().as_int().unwrap_or(0)
}

macro_rules! thunk {
    ($name:ident, $func:ident) => {
        unsafe fn $name(fp1: usize) {
            let r = unsafe { $func(fp1, 0) };
            if suspending() {
                return;
            }
            w().set_resume_value(Value::int(r));
        }
    };
}

macro_rules! boot {
    ($name:ident, $func:ident) => {
        unsafe extern "C" fn $name(
            _worker: *mut c_void,
            args: *const Value,
            argc: usize,
            out: *mut Value,
            _type_args: *const Value,
            _type_arg_count: usize,
        ) {
            let x = if argc > 0 {
                unsafe { (*args).as_int().unwrap_or(0) }
            } else {
                0
            };
            let fp = w().top_fp();
            let r = unsafe { $func(fp, x) };
            if suspending() {
                return;
            }
            unsafe { *out = Value::int(r) };
        }
    };
}

// ============================================================================
// Fake compiled functions
// ============================================================================

/// Yields, adds 10, yields again, returns twice the sum.
unsafe fn f_yield_twice(fp: usize, x: i64) -> i64 {
    let (fp, resume) = mode(fp);
    let (my, mut stage) = if resume {
        (fp, unsafe { site_of(fp) })
    } else {
        let Some(my) = (unsafe { enter(fp, FRAME32) }) else {
            return 0;
        };
        unsafe { *i64_slot(my, 8) = x };
        (my, 0)
    };
    if stage == 0 {
        unsafe { set_site(my, S_YT_A) };
        unsafe { baml_rt_yield() };
        if suspending() {
            return 0;
        }
        stage = S_YT_A;
    }
    if stage == S_YT_A {
        unsafe { *i64_slot(my, 8) += 10 };
        unsafe { set_site(my, S_YT_B) };
        unsafe { baml_rt_yield() };
        if suspending() {
            return 0;
        }
    }
    unsafe { *i64_slot(my, 8) * 2 }
}
thunk!(t_yield_twice, f_yield_twice);
boot!(boot_yield_twice, f_yield_twice);

/// Yields once and returns `x + 1`.
unsafe fn f_leaf(fp: usize, x: i64) -> i64 {
    let (fp, resume) = mode(fp);
    let my = if resume {
        fp
    } else {
        let Some(my) = (unsafe { enter(fp, FRAME32) }) else {
            return 0;
        };
        unsafe { *i64_slot(my, 8) = x };
        unsafe { set_site(my, S_LEAF) };
        unsafe { baml_rt_yield() };
        if suspending() {
            return 0;
        }
        my
    };
    unsafe { *i64_slot(my, 8) + 1 }
}
thunk!(t_leaf, f_leaf);

/// Calls `f_leaf(x)` and returns ten times the result.
unsafe fn f_mid(fp: usize, x: i64) -> i64 {
    let (fp, resume) = mode(fp);
    let r = if resume {
        resumed_int()
    } else {
        let Some(my) = (unsafe { enter(fp, FRAME32) }) else {
            return 0;
        };
        unsafe { set_site(my, S_MID) };
        let r = unsafe { f_leaf(my, x) };
        if suspending() {
            return 0;
        }
        r
    };
    r * 10
}
thunk!(t_mid, f_mid);

/// Calls `f_mid(x)` and adds 5.
unsafe fn f_top(fp: usize, x: i64) -> i64 {
    let (fp, resume) = mode(fp);
    let r = if resume {
        resumed_int()
    } else {
        let Some(my) = (unsafe { enter(fp, FRAME32) }) else {
            return 0;
        };
        unsafe { set_site(my, S_TOP) };
        let r = unsafe { f_mid(my, x) };
        if suspending() {
            return 0;
        }
        r
    };
    r + 5
}
thunk!(t_top, f_top);
boot!(boot_top, f_top);

/// Yields, then raises a panic after it is resumed.
unsafe fn f_throw(fp: usize, _x: i64) -> i64 {
    let (fp, resume) = mode(fp);
    if !resume {
        let Some(my) = (unsafe { enter(fp, FRAME32) }) else {
            return 0;
        };
        unsafe { set_site(my, S_THROW) };
        unsafe { baml_rt_yield() };
        if suspending() {
            return 0;
        }
    }
    w().throw_panic(RtPanic::UserPanic("boom after resume"));
    0
}
thunk!(t_throw, f_throw);
boot!(boot_throw, f_throw);

/// Calls `f_throw` and catches the exception: returns 99 if one arrived.
unsafe fn f_catch(fp: usize, _x: i64) -> i64 {
    let (fp, resume) = mode(fp);
    let r = if resume {
        resumed_int()
    } else {
        let Some(my) = (unsafe { enter(fp, FRAME32) }) else {
            return 0;
        };
        unsafe { set_site(my, S_CATCH) };
        let r = unsafe { f_throw(my, 0) };
        if suspending() {
            return 0;
        }
        r
    };
    if w().has_exception() {
        w().clear_exception();
        return 99;
    }
    r
}
thunk!(t_catch, f_catch);
boot!(boot_catch, f_catch);

/// Child task body for `f_spawn_await`: runs `f_yield_twice(1)` (= 22).
unsafe extern "C" fn boot_child(
    _worker: *mut c_void,
    _args: *const Value,
    _argc: usize,
    out: *mut Value,
    _type_args: *const Value,
    _type_arg_count: usize,
) {
    let r = unsafe { f_yield_twice(w().top_fp(), 1) };
    if suspending() {
        return;
    }
    unsafe { *out = Value::int(r) };
}

/// Child task body that sleeps for a long time (for cancellation).
unsafe extern "C" fn boot_long_sleep(
    _worker: *mut c_void,
    _args: *const Value,
    _argc: usize,
    out: *mut Value,
    _type_args: *const Value,
    _type_arg_count: usize,
) {
    let r = unsafe { f_sleep(w().top_fp(), 1_000_000_000_000) };
    if suspending() {
        return;
    }
    unsafe { *out = Value::int(r) };
}

fn closure_for(boot: bex2_abi::TrampolineFn) -> Value {
    let entry =
        unsafe { EntryPoint::from_ptr(NonNull::new(boot as *const () as *mut u8).unwrap()) };
    unsafe { w().alloc_closure_from_values(entry, None, CalleeLayout::EMPTY, &[], &[]) }
}

/// `x == 0`: spawns `boot_child` and awaits its future.
/// `x == 1`: spawns `boot_long_sleep`, yields, cancels it, and awaits it;
/// returns 1 if the await raised the cancellation.
unsafe fn f_spawn_await(fp: usize, x: i64) -> i64 {
    let (fp, resume) = mode(fp);
    if !resume {
        let Some(my) = (unsafe { enter(fp, FRAME48) }) else {
            return 0;
        };
        unsafe { *i64_slot(my, 8) = x };
        // `spawn` may collect, so the frame is current first.
        unsafe { set_site(my, S_SPAWN_AWAIT) };
        let entry = closure_for(if x == 0 { boot_child } else { boot_long_sleep });
        let (eh, ep) = value_to_parts(entry);
        let mut fut = Value::NULL;
        unsafe {
            baml_rt_spawn_closure_typed(ptr::from_mut(w()), eh, ep, 0, 0, &raw mut fut);
        }
        unsafe { *value_slot(my, 16) = fut };
        if x == 1 {
            // Cancel right away: the child has not run yet, so this also
            // covers cancelling a task that never started. The suspended case
            // is covered by `cancels_a_suspended_task`.
            let (fh, fp_) = value_to_parts(fut);
            unsafe { baml_rt_future_cancel(ptr::from_mut(w()), fh, fp_) };
        }
        let (fh, fpay) = value_to_parts(unsafe { *value_slot(my, 16) });
        unsafe { set_site(my, S_SPAWN_AWAIT) };
        let r: ValueParts = unsafe { baml_rt_await_slow(fh, fpay, 0) };
        if suspending() {
            return 0;
        }
        let _ = r;
    }
    if w().has_exception() {
        w().clear_exception();
        return -1;
    }
    resumed_int()
}
thunk!(t_spawn_await, f_spawn_await);
boot!(boot_spawn_await, f_spawn_await);

/// Sleeps `ns` nanoseconds and returns 1.
unsafe fn f_sleep(fp: usize, ns: i64) -> i64 {
    let (fp, resume) = mode(fp);
    if !resume {
        let Some(my) = (unsafe { enter(fp, FRAME32) }) else {
            return 0;
        };
        unsafe { set_site(my, S_SLEEP) };
        let (h, p) = value_to_parts(Value::int(ns));
        let _ = unsafe { baml_rt_sleep(h, p, 0) };
        if suspending() {
            return 0;
        }
    }
    if w().has_exception() {
        return 0;
    }
    1
}
thunk!(t_sleep, f_sleep);
boot!(boot_sleep, f_sleep);

/// Recurses `n` levels with 64-byte frames, yielding every 100 levels; returns
/// the depth reached.
unsafe fn f_rec(fp: usize, n: i64) -> i64 {
    let (fp, resume) = mode(fp);
    if resume {
        let my = fp;
        let r = resumed_int();
        let _ = my;
        return r + 1;
    }
    let Some(my) = (unsafe { enter(fp, 64) }) else {
        return 0;
    };
    if n == 0 {
        return 0;
    }
    unsafe { set_site(my, S_REC) };
    let r = unsafe { f_rec(my, n - 1) };
    if suspending() || w().has_exception() {
        return 0;
    }
    r + 1
}
thunk!(t_rec, f_rec);
boot!(boot_rec, f_rec);

static LOG: Mutex<Vec<i64>> = Mutex::new(Vec::new());

/// Loops `iterations` times logging `id` each time, with a back-edge fuel
/// poll that yields when `baml_rt_safepoint_poll` asks.
unsafe fn f_loop(fp: usize, arg: i64) -> i64 {
    let (fp, resume) = mode(fp);
    let my = if resume {
        fp
    } else {
        let Some(my) = (unsafe { enter(fp, FRAME32) }) else {
            return 0;
        };
        unsafe { *i64_slot(my, 8) = arg };
        unsafe { *i64_slot(my, 16) = 0 };
        my
    };
    let id = unsafe { *i64_slot(my, 8) } / 1000;
    let iterations = unsafe { *i64_slot(my, 8) } % 1000;
    loop {
        let i = unsafe { *i64_slot(my, 16) };
        if i >= iterations {
            return id;
        }
        LOG.lock().unwrap().push(id);
        unsafe { *i64_slot(my, 16) = i + 1 };
        // Back edge: spend fuel, poll when it runs out.
        let fuel = w().fuel() - 1;
        w().set_fuel(fuel);
        if fuel <= 0 && safepoint_poll(w()) != 0 {
            unsafe { set_site(my, S_LOOP_POLL) };
            unsafe { baml_rt_yield() };
            if suspending() {
                return 0;
            }
        }
    }
}
thunk!(t_loop, f_loop);
boot!(boot_loop, f_loop);

static GC_ADDRS: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// Allocates a string, keeps it in a `Value` slot and its raw address in a
/// raw-pointer slot, collects while running, yields (the driver's caller
/// collects again while the task is suspended), and checks both slots after
/// resuming. Returns the string's length.
unsafe fn f_gc(fp: usize, _x: i64) -> i64 {
    let (fp, resume) = mode(fp);
    let my = if resume {
        fp
    } else {
        let Some(my) = (unsafe { enter(fp, FRAME48) }) else {
            return 0;
        };
        unsafe { set_site(my, S_GC) };
        let s = w().alloc_string_val("hello, frames");
        unsafe { *value_slot(my, 16) = s };
        let raw = s.as_ptr().unwrap().addr().as_ptr() as usize;
        unsafe { *(my as *mut usize).byte_add(8) = raw };
        GC_ADDRS.lock().unwrap().push(raw);
        // A collection while this frame is the running task's top frame.
        let _ = w().collect(0);
        let after = unsafe { (*value_slot(my, 16)).as_ptr().unwrap().addr().as_ptr() as usize };
        GC_ADDRS.lock().unwrap().push(after);
        unsafe { set_site(my, S_GC) };
        unsafe { baml_rt_yield() };
        if suspending() {
            return 0;
        }
        my
    };
    let v = unsafe { *value_slot(my, 16) };
    let addr = v.as_ptr().unwrap().addr().as_ptr() as usize;
    let raw = unsafe { *(my as *const usize).byte_add(8) };
    assert_eq!(
        addr, raw,
        "raw-pointer slot not updated with the Value slot"
    );
    GC_ADDRS.lock().unwrap().push(addr);
    let s = unsafe { read_string_str(v) }.expect("string survived");
    assert_eq!(s, "hello, frames");
    s.len() as i64
}
thunk!(t_gc, f_gc);
boot!(boot_gc, f_gc);

// ============================================================================
// Tests
// ============================================================================

unsafe extern "C" fn boot_add_one(
    _worker: *mut c_void,
    args: *const Value,
    _argc: usize,
    out: *mut Value,
    _type_args: *const Value,
    _type_arg_count: usize,
) {
    unsafe { *out = Value::int((*args).as_int().unwrap() + 1) };
}

#[test]
fn completes_without_suspending() {
    let mut e = env();
    let id = e.root(boot_add_one, 41);
    assert_eq!(
        e.run(),
        DriverStatus::Idle {
            next_deadline_ns: None
        }
    );
    assert_eq!(e.returned_int(id), 42);
}

#[test]
fn suspends_and_resumes_in_one_frame() {
    let mut e = env();
    let id = e.root(boot_leaf, 6);
    e.run();
    assert_eq!(e.returned_int(id), 7);
}
boot!(boot_leaf, f_leaf);

#[test]
fn resumed_frame_suspends_again() {
    let mut e = env();
    let id = e.root(boot_yield_twice, 1);
    e.run();
    assert_eq!(e.returned_int(id), 22);
}

#[test]
fn resumes_through_three_frames() {
    let mut e = env();
    let id = e.root(boot_top, 3);
    e.run();
    assert_eq!(e.returned_int(id), (3 + 1) * 10 + 5);
}

#[test]
fn exception_after_resume_reaches_caller_frame() {
    let mut e = env();
    let caught = e.root(boot_catch, 0);
    let uncaught = e.root(boot_throw, 0);
    e.run();
    assert_eq!(e.returned_int(caught), 99);
    assert!(matches!(
        e.sched.root_outcome(uncaught),
        RootTaskOutcome::Threw { .. }
    ));
}

#[test]
fn awaits_future_completed_by_another_task() {
    let mut e = env();
    let id = e.root(boot_spawn_await, 0);
    e.run();
    assert_eq!(e.returned_int(id), 22);
}

#[test]
fn cancels_unstarted_child() {
    let mut e = env();
    let id = e.root(boot_spawn_await, 1);
    e.run();
    assert_eq!(e.returned_int(id), -1);
}

static FAKE_NOW: AtomicU64 = AtomicU64::new(1_000);

fn fake_clock() -> u64 {
    FAKE_NOW.load(Ordering::SeqCst)
}

#[test]
fn sleep_uses_clock_and_driver_reports_deadline() {
    set_monotonic_clock(fake_clock);
    let mut e = env();
    let id = e.root(boot_sleep, 5_000);
    let status = e.run();
    assert_eq!(
        status,
        DriverStatus::Idle {
            next_deadline_ns: Some(6_000)
        }
    );
    assert!(matches!(e.sched.root_outcome(id), RootTaskOutcome::Pending));
    FAKE_NOW.store(5_999, Ordering::SeqCst);
    e.run();
    assert!(matches!(e.sched.root_outcome(id), RootTaskOutcome::Pending));
    FAKE_NOW.store(6_000, Ordering::SeqCst);
    assert_eq!(
        e.run(),
        DriverStatus::Idle {
            next_deadline_ns: None
        }
    );
    assert_eq!(e.returned_int(id), 1);
}

/// Child body that sleeps for 1000 ns.
unsafe extern "C" fn boot_short_sleep_child(
    _worker: *mut c_void,
    _args: *const Value,
    _argc: usize,
    out: *mut Value,
    _type_args: *const Value,
    _type_arg_count: usize,
) {
    let r = unsafe { f_sleep(w().top_fp(), 1_000_000_000_000) };
    if suspending() {
        return;
    }
    unsafe { *out = Value::int(r) };
}

#[test]
fn cancels_a_suspended_task() {
    set_monotonic_clock(fake_clock);
    let mut e = env();
    // Spawn a sleeping child from outside any task, through a root that only
    // spawns and returns its future.
    let spawner = unsafe {
        e.sched
            .spawn_root_task(boot_spawn_only, vec![Value::int(0)], vec![])
    };
    let status = e.run();
    assert!(matches!(
        status,
        DriverStatus::Idle {
            next_deadline_ns: Some(_)
        }
    ));
    let fut = match e.sched.root_outcome(spawner) {
        RootTaskOutcome::Returned(f) => f,
        other => panic!("spawner: {other:?}"),
    };
    let pin = e.sched.pin_values(vec![fut]);
    // The child is now parked in its sleep. Cancel it.
    let fut = e.sched.pinned_values(pin)[0];
    let (fh, fp) = value_to_parts(fut);
    assert_eq!(
        unsafe { baml_rt_future_cancel(&raw mut *e.worker, fh, fp) },
        1
    );
    assert_eq!(
        e.run(),
        DriverStatus::Idle {
            next_deadline_ns: None
        }
    );
    let fut = e.sched.unpin_values(pin)[0];
    let fut = bex2_scheduler::value_as_future(fut).expect("future");
    assert_eq!(
        unsafe { bex2_scheduler::future_status(fut) },
        bex2_heap_types::FUTURE_CANCELLED
    );
}

unsafe extern "C" fn boot_spawn_only(
    _worker: *mut c_void,
    _args: *const Value,
    _argc: usize,
    out: *mut Value,
    _type_args: *const Value,
    _type_arg_count: usize,
) {
    let entry = closure_for(boot_short_sleep_child);
    let (eh, ep) = value_to_parts(entry);
    unsafe { baml_rt_spawn_closure_typed(ptr::from_mut(w()), eh, ep, 0, 0, out) };
}

#[test]
fn runs_many_tasks() {
    let mut e = env();
    let ids: Vec<_> = (0..500).map(|i| e.root(boot_top, i)).collect();
    e.run();
    for (i, id) in ids.into_iter().enumerate() {
        assert_eq!(e.returned_int(id), (i as i64 + 1) * 10 + 5);
    }
}

#[test]
fn fuel_exhaustion_yields_between_tasks() {
    StacklessConfig {
        fuel: 3,
        time_slice_ns: 0,
        ..StacklessConfig::default()
    }
    .apply();
    let mut e = env();
    let a = e.root(boot_loop, 1000 + 9);
    let b = e.root(boot_loop, 2000 + 9);
    e.run();
    assert_eq!(e.returned_int(a), 1);
    assert_eq!(e.returned_int(b), 2);
    let log = LOG.lock().unwrap().clone();
    assert_eq!(log.len(), 18);
    // With 3 fuel per slice, the tasks alternate in runs of three.
    assert_eq!(&log[..6], &[1, 1, 1, 2, 2, 2]);
    assert_eq!(&log[6..12], &[1, 1, 1, 2, 2, 2]);
}

#[test]
fn moving_collection_updates_suspended_frames() {
    let mut e = env();
    let id = e.root(boot_gc, 0);
    // First run: the task allocates, collects while running, and yields; the
    // driver requeues it, so run it as part of the same pass only after a
    // collection from outside. Use a budget of zero to stop after one item.
    let status = e.sched.run_until_idle(&mut e.worker, Some(0));
    assert_eq!(status, DriverStatus::Yielded);
    assert!(matches!(e.sched.root_outcome(id), RootTaskOutcome::Pending));
    // Collect while the task is suspended: its frame is found from its saved
    // stack pointer.
    let _ = e.worker.collect(0);
    let _ = e.worker.collect(0);
    e.run();
    assert_eq!(e.returned_int(id), "hello, frames".len() as i64);
    let addrs = GC_ADDRS.lock().unwrap().clone();
    assert_eq!(addrs.len(), 3);
    // The collector moved the young string at least once.
    assert!(
        addrs[0] != addrs[1] || addrs[1] != addrs[2],
        "string never moved: {addrs:x?}"
    );
}

#[test]
fn deep_recursion_raises_stack_overflow() {
    StacklessConfig {
        task_stack_size: 16 * 1024,
        ..StacklessConfig::default()
    }
    .apply();
    let mut e = env();
    let ok = e.root(boot_rec, 100);
    let overflow = e.root(boot_rec, 100_000);
    e.run();
    assert_eq!(e.returned_int(ok), 100);
    match e.sched.root_outcome(overflow) {
        RootTaskOutcome::Threw { value, .. } => {
            let cls = e
                .worker
                .runtime()
                .resolve_or_synth_well_known(bex2_abi::WellKnownClass::StackOverflow);
            let inst = value.as_ptr().expect("panic instance");
            let inst = unsafe { inst.cast::<bex2_heap_types::InstanceObject>().as_ref() };
            assert!(*inst.class() == cls, "not a StackOverflow panic");
        }
        other => panic!("expected StackOverflow, got {other:?}"),
    }
}
