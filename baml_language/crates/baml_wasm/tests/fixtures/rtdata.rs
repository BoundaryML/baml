//! A runtime-like module for the static-data shaking tests
//! (`tests/link_data.rs`).
//!
//! Each `t_*` export exercises one way static data refers to code or to
//! other data; the `x_*` exports are the only users of some data and are
//! dropped by the tests' export filter, so that data and the code it points
//! to become unreachable. The tests run every `t_*` export on the module as
//! built and after linking, and compare the results.
//!
//! The checked-in `rtdata_relocs.wasm` is built from this file with Rust
//! 1.98.0, from this directory:
//!
//! ```text
//! rustc +1.98.0 --edition 2024 --target wasm32-unknown-unknown --crate-type cdylib \
//!   -C opt-level=s -C panic=abort -C debuginfo=0 -C strip=debuginfo \
//!   -C link-arg=--export-table -C link-arg=--growable-table -C link-arg=--emit-relocs \
//!   rtdata.rs -o rtdata_relocs.wasm
//! ```

#![allow(unsafe_code, clippy::missing_safety_doc)]

use core::hint::black_box;

// --- Trait objects: vtables in static data. ---

pub trait Shape: Sync {
    fn area(&self) -> i64;
    fn sides(&self) -> i64;
}

pub struct Square(i64);
pub struct Rect(i64, i64);
pub struct Circle(i64);

impl Shape for Square {
    #[inline(never)]
    fn area(&self) -> i64 {
        self.0 * self.0
    }
    #[inline(never)]
    fn sides(&self) -> i64 {
        4
    }
}

impl Shape for Rect {
    #[inline(never)]
    fn area(&self) -> i64 {
        self.0 * self.1
    }
    #[inline(never)]
    fn sides(&self) -> i64 {
        4 + black_box(0)
    }
}

impl Shape for Circle {
    #[inline(never)]
    fn area(&self) -> i64 {
        3 * self.0 * self.0 + 0x0C1C
    }
    #[inline(never)]
    fn sides(&self) -> i64 {
        0x0C1C1E
    }
}

static SQUARE: Square = Square(7);
static RECT: Rect = Rect(3, 4);
static CIRCLE: Circle = Circle(5);

/// The registry live code reads.
static LIVE_SHAPES: [&dyn Shape; 2] = [&SQUARE, &RECT];
/// A registry only a removed export reads: its vtable (and `Circle`'s
/// methods) must go.
static DEAD_SHAPES: [&dyn Shape; 1] = [&CIRCLE];

/// `area * 10 + sides` of `LIVE_SHAPES[i % 2]`, through the vtable.
#[unsafe(no_mangle)]
pub extern "C" fn t_shapes(i: u32) -> i64 {
    let s = black_box(&LIVE_SHAPES)[(i % 2) as usize];
    s.area() * 10 + s.sides()
}

#[unsafe(no_mangle)]
pub extern "C" fn x_dead_shapes() -> i64 {
    black_box(&DEAD_SHAPES)[0].area()
}

// --- Data pointing to data pointing to code. ---

pub struct Link {
    pub val: i64,
    pub f: extern "C" fn(i64) -> i64,
    pub next: Option<&'static Link>,
}

#[inline(never)]
extern "C" fn add_ten(x: i64) -> i64 {
    x + 10
}
#[inline(never)]
extern "C" fn times_three(x: i64) -> i64 {
    x * 3
}
#[inline(never)]
extern "C" fn minus_one(x: i64) -> i64 {
    x - 1
}
#[inline(never)]
extern "C" fn dead_link_fn(x: i64) -> i64 {
    x ^ 0x0DEAD
}

static L3: Link = Link {
    val: 300,
    f: minus_one,
    next: None,
};
static L2: Link = Link {
    val: 20,
    f: times_three,
    next: Some(&L3),
};
static L1: Link = Link {
    val: 1,
    f: add_ten,
    next: Some(&L2),
};
static DEAD_LINK: Link = Link {
    val: 0x0DEAD,
    f: dead_link_fn,
    next: Some(&L3),
};

/// Walks `L1 -> L2 -> L3`, applying each link's function and adding its
/// value: only `L1`'s address appears in code.
#[unsafe(no_mangle)]
pub extern "C" fn t_chain(x: i64) -> i64 {
    let mut acc = x;
    let mut cur = Some(black_box(&L1));
    while let Some(l) = cur {
        acc = (l.f)(acc) + l.val;
        cur = l.next;
    }
    acc
}

#[unsafe(no_mangle)]
pub extern "C" fn x_dead_link() -> i64 {
    (black_box(&DEAD_LINK).f)(1)
}

// --- Addresses into the middle of a symbol. ---

static TABLE: [u32; 64] = {
    let mut t = [0u32; 64];
    let mut i = 0;
    while i < 64 {
        t[i] = (i as u32) * 7 + 1;
        i += 1;
    }
    t
};

/// Reads `TABLE[40]` and `TABLE[45]` through a pointer to `TABLE[40]` (a
/// relocation with an addend), then `TABLE[0]` and `TABLE[3]` by stepping
/// back from it.
#[unsafe(no_mangle)]
pub extern "C" fn t_middle() -> i64 {
    let p: *const u32 = black_box(&TABLE[40]);
    unsafe {
        let a = p.read();
        let b = p.add(5).read();
        let c = p.sub(40).read();
        let d = p.sub(37).read();
        i64::from(a) * 1_000_000 + i64::from(b) * 10_000 + i64::from(c) * 100 + i64::from(d)
    }
}

// --- Strings. ---

static GREETING: &str = "static greeting text, kept";
static FAREWELL: &str = "zz farewell text only a removed export reads zz";

/// The byte sum of `GREETING`.
#[unsafe(no_mangle)]
pub extern "C" fn t_string_sum() -> i64 {
    black_box(GREETING).bytes().map(i64::from).sum()
}

#[unsafe(no_mangle)]
pub extern "C" fn x_farewell_len() -> i64 {
    black_box(FAREWELL).len() as i64
}

// --- Function pointer tables. ---

type Op = extern "C" fn(i64, i64) -> i64;

#[inline(never)]
extern "C" fn op_add(a: i64, b: i64) -> i64 {
    a + b
}
#[inline(never)]
extern "C" fn op_mul(a: i64, b: i64) -> i64 {
    a * b
}
#[inline(never)]
extern "C" fn op_dead_pow(a: i64, b: i64) -> i64 {
    a.pow(b as u32) + 0x0DEAD
}

static LIVE_OPS: [Op; 2] = [op_add, op_mul];
static DEAD_OPS: [Op; 1] = [op_dead_pow];

#[unsafe(no_mangle)]
pub extern "C" fn t_ops(k: u32, a: i64, b: i64) -> i64 {
    black_box(&LIVE_OPS)[(k % 2) as usize](a, b)
}

#[unsafe(no_mangle)]
pub extern "C" fn x_dead_ops(a: i64, b: i64) -> i64 {
    black_box(&DEAD_OPS)[0](a, b)
}

// --- Mutable statics. ---

static mut COUNTER: i64 = 41;

/// Increments a mutable static initialized in `.data`.
#[unsafe(no_mangle)]
pub extern "C" fn t_counter() -> i64 {
    unsafe {
        let p = &raw mut COUNTER;
        *p += 1;
        *p
    }
}

// --- A static only the program reads (by address). ---

/// Exported as a global holding its address. Nothing in this module reads
/// it; a program compiled against that address reads `CELLS[1]`.
#[unsafe(no_mangle)]
pub static CELLS: [i64; 3] = [111, 222_222, 333];

// --- Weak references. ---

type Hook = fn(i64) -> i64;

#[inline(never)]
fn weak_target(x: i64) -> i64 {
    x * 1000 + 7
}

/// A weak reference to `weak_target` (the `__BAML_WEAK_` marker).
#[allow(non_upper_case_globals)]
static __BAML_WEAK_TEST_HOOK: Option<Hook> = Some(weak_target);

/// Keeps `weak_target`.
#[unsafe(no_mangle)]
pub extern "C" fn baml_feature_test_hook() -> usize {
    black_box(weak_target as Hook) as usize
}

/// `weak_target(x)`, or -1 if the linker removed it.
#[unsafe(no_mangle)]
pub extern "C" fn t_weak(x: i64) -> i64 {
    match unsafe { core::ptr::read_volatile(&raw const __BAML_WEAK_TEST_HOOK) } {
        Some(f) => f(x),
        None => -1,
    }
}
