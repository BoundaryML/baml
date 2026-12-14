//! A small runtime-like module for the linker tests (`tests/link.rs`).
//!
//! It has the shape of the real runtime module: it defines and exports the
//! memory and a growable table, exports a worker static as the immutable
//! global `BAML_WASM_WORKER`, imports host functions from `baml_host`, keeps
//! function pointers in its table (from static data and from code), calls back
//! through a function pointer supplied by the program, and has functions the
//! test programs never use.
//!
//! The checked-in `rtmini.wasm` and `rtmini_relocs.wasm` are built from this
//! file with Rust 1.98.0, from this directory:
//!
//! ```text
//! rustc +1.98.0 --edition 2024 --target wasm32-unknown-unknown --crate-type cdylib \
//!   -C opt-level=s -C panic=abort -C debuginfo=0 -C strip=debuginfo \
//!   -C link-arg=--export-table -C link-arg=--growable-table \
//!   rtmini.rs -o rtmini.wasm
//! rustc +1.98.0 --edition 2024 --target wasm32-unknown-unknown --crate-type cdylib \
//!   -C opt-level=s -C panic=abort -C debuginfo=0 -C strip=debuginfo \
//!   -C link-arg=--export-table -C link-arg=--growable-table -C link-arg=--emit-relocs \
//!   rtmini.rs -o rtmini_relocs.wasm
//! ```

#![allow(unsafe_code, clippy::missing_safety_doc)]

use std::fmt::Write as _;

/// The worker. Field offsets: `counter` 0, `status` 8, `last` 16.
#[repr(C)]
pub struct Worker {
    pub counter: u64,
    pub status: u64,
    pub last: i64,
}

#[unsafe(no_mangle)]
pub static mut BAML_WASM_WORKER: Worker = Worker {
    counter: 1000,
    status: 0,
    last: 0,
};

/// A boxed value: header and payload.
#[repr(C)]
pub struct Pair {
    pub h: u64,
    pub p: u64,
}

#[link(wasm_import_module = "baml_host")]
unsafe extern "C" {
    fn now_ns() -> i64;
    fn write(fd: i32, ptr: *const u8, len: usize);
    fn random_fill(ptr: *mut u8, len: usize);
}

// --- Function pointers referenced from static data. ---

#[inline(never)]
extern "C" fn op_add(a: i64, b: i64) -> i64 {
    a.wrapping_add(b)
}
#[inline(never)]
extern "C" fn op_sub(a: i64, b: i64) -> i64 {
    a.wrapping_sub(b)
}
#[inline(never)]
extern "C" fn op_mul(a: i64, b: i64) -> i64 {
    a.wrapping_mul(b)
}
#[inline(never)]
extern "C" fn op_xor_rot(a: i64, b: i64) -> i64 {
    (a ^ b).rotate_left(7)
}

type Op = extern "C" fn(i64, i64) -> i64;

#[unsafe(no_mangle)]
pub static OPS: [Op; 4] = [op_add, op_sub, op_mul, op_xor_rot];

/// Static data the runtime reads.
static PRIMES: [u32; 8] = [2, 3, 5, 7, 11, 13, 17, 19];

// --- Function pointers taken in code. ---

#[inline(never)]
extern "C" fn k_double(x: i64) -> i64 {
    x.wrapping_mul(2)
}
#[inline(never)]
extern "C" fn k_negate(x: i64) -> i64 {
    x.wrapping_neg()
}
#[inline(never)]
extern "C" fn k_unused_triple(x: i64) -> i64 {
    x.wrapping_mul(3)
}
#[inline(never)]
extern "C" fn k_unused_square(x: i64) -> i64 {
    x.wrapping_mul(x)
}

type Unary = extern "C" fn(i64) -> i64;

#[inline(never)]
fn pick(k: u32) -> Unary {
    if k & 1 == 0 { k_double } else { k_negate }
}

#[inline(never)]
fn pick_unused(k: u32) -> Unary {
    if k & 1 == 0 {
        k_unused_triple
    } else {
        k_unused_square
    }
}

// --- Entry points the test programs import. ---

#[unsafe(no_mangle)]
pub extern "C" fn baml_rt_add(a: i64, b: i64) -> i64 {
    a.wrapping_add(b)
}

/// Applies `OPS[op % 4]`, an indirect call through a table slot that only
/// static data refers to.
#[unsafe(no_mangle)]
pub extern "C" fn baml_rt_apply(op: u32, a: i64, b: i64) -> i64 {
    let ops = core::hint::black_box(&OPS);
    ops[(op % 4) as usize](a, b)
}

/// Applies a code-selected function pointer.
#[unsafe(no_mangle)]
pub extern "C" fn baml_rt_unary(k: u32, x: i64) -> i64 {
    core::hint::black_box(pick(k))(x)
}

/// Reads a `u64` at an absolute address (program data).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_read_u64(addr: *const u64) -> u64 {
    unsafe { addr.read_unaligned() }
}

/// Sums `n` little-endian `u32` words at `ptr`, weighted by the primes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_weighted_sum(ptr: *const u32, n: usize) -> u64 {
    let mut s = 0u64;
    for i in 0..n {
        let w = unsafe { ptr.add(i).read_unaligned() };
        s = s.wrapping_add(u64::from(w) * u64::from(PRIMES[i % PRIMES.len()]));
    }
    s
}

/// Calls a program function through the table: `f(worker, x)`, then records
/// the result in the worker.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_call_back(
    w: *mut Worker,
    f: extern "C" fn(*mut Worker, i64) -> i64,
    x: i64,
) -> i64 {
    let r = f(w, x);
    unsafe {
        (*w).counter += 1;
        (*w).last = r;
    }
    r
}

/// Increments the worker counter and returns it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_worker_bump(w: *mut Worker) -> u64 {
    unsafe {
        (*w).counter += 1;
        (*w).counter
    }
}

/// Returns a value through a hidden out-pointer.
#[unsafe(no_mangle)]
pub extern "C" fn baml_rt_make_pair(h: u64, p: u64) -> Pair {
    Pair {
        h: h ^ 0x5555,
        p: p.wrapping_add(h),
    }
}

/// The host clock.
#[unsafe(no_mangle)]
pub extern "C" fn baml_rt_now() -> i64 {
    unsafe { now_ns() }
}

/// Allocates `n` bytes filled with `byte` from the Rust heap and leaks them.
#[unsafe(no_mangle)]
pub extern "C" fn baml_rt_alloc_fill(n: usize, byte: u8) -> *mut u8 {
    let v = vec![byte; n];
    Vec::leak(v).as_mut_ptr()
}

// --- Host entry points (kept by the default export rules). ---

static mut REGISTERED: u32 = 0;

#[unsafe(no_mangle)]
pub extern "C" fn baml_wasm_init() -> u32 {
    unsafe { (*core::ptr::addr_of!(BAML_WASM_WORKER)).counter as u32 }
}

/// Records a program descriptor; returns its first word.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_wasm_register_program(desc: *const u32) -> u32 {
    unsafe {
        REGISTERED = desc as u32;
        desc.read()
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn baml_wasm_registered() -> u32 {
    unsafe { REGISTERED }
}

#[unsafe(no_mangle)]
pub extern "C" fn baml_wasm_alloc(n: usize) -> *mut u8 {
    baml_rt_alloc_fill(n, 0)
}

// --- Functions no test program uses. ---

/// Writes a formatted line to the host.
#[unsafe(no_mangle)]
pub extern "C" fn baml_rt_unused_log(x: i64, y: f64) {
    let mut s = String::new();
    let _ = write!(s, "x={x} y={y:.3}");
    unsafe { write(1, s.as_ptr(), s.len()) };
}

/// Sorts `n` words in place.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_unused_sort(ptr: *mut i64, n: usize) {
    let s = unsafe { core::slice::from_raw_parts_mut(ptr, n) };
    s.sort_unstable();
}

/// Fills a buffer with host randomness.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_unused_random(ptr: *mut u8, len: usize) {
    unsafe { random_fill(ptr, len) };
}

/// Applies a code-selected function pointer that only this function takes.
#[unsafe(no_mangle)]
pub extern "C" fn baml_rt_unused_unary(k: u32, x: i64) -> i64 {
    core::hint::black_box(pick_unused(k))(x)
}

#[inline(never)]
extern "C" fn op_only_in_data(a: i64, b: i64) -> i64 {
    a.wrapping_mul(1000).wrapping_add(b)
}

/// Function pointers that only an unused function reads. The linker keeps
/// static data whole, so `op_only_in_data` must survive tree shaking.
#[unsafe(no_mangle)]
pub static UNUSED_OPS: [Op; 1] = [op_only_in_data];

#[unsafe(no_mangle)]
pub extern "C" fn baml_rt_unused_apply(a: i64, b: i64) -> i64 {
    core::hint::black_box(&UNUSED_OPS)[0](a, b)
}
