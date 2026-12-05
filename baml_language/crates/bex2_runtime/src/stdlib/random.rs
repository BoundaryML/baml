//! Native BEP-092 implementations for `baml.random` (`SystemRandom`,
//! `Xoshiro256PlusPlus`, and `ChaCha20`).

use std::{
    ffi::c_void,
    sync::{Mutex, PoisonError},
};

use baml_heap2_types::Value;
use bex2_heap::OSWorker;
use rand_chacha::ChaCha20Rng;
use rand_core::{RngCore, SeedableRng};
use rand_xoshiro::Xoshiro256PlusPlus;

use super::{
    alloc_baml_rust_class, arg, read_baml_rust_class, read_int, start_ready_async,
    throw_baml_panic, write_out,
};
use crate::ops::read_bytes_slice;

/// Minimum seed length, in bytes, for the seedable PRNGs.
const SEED_LEN: usize = 32;

fn seed_array(seed: &[u8]) -> Result<[u8; SEED_LEN], String> {
    let head = seed.get(..SEED_LEN).ok_or_else(|| {
        format!(
            "Rng seed must be at least {SEED_LEN} bytes, got {}",
            seed.len()
        )
    })?;
    let mut arr = [0u8; SEED_LEN];
    arr.copy_from_slice(head);
    Ok(arr)
}

fn byte_count(bytes: i64) -> Result<usize, String> {
    usize::try_from(bytes)
        .map_err(|_| format!("Rng.random: byte count must be non-negative, got {bytes}"))
}

fn try_alloc_zeroed(n: usize) -> Result<Vec<u8>, String> {
    let mut buf = Vec::new();
    buf.try_reserve(n)
        .map_err(|_| format!("Rng.random: allocation of {n} bytes failed"))?;
    buf.resize(n, 0u8);
    Ok(buf)
}

// ============================================================================
// SystemRandom (OS entropy via `getrandom`)
// ============================================================================

/// `baml.random.SystemRandom._random(self, bytes: int) -> uint8array throws never` (ASYNC)
#[unsafe(export_name = "__baml_rust_M_4_baml_1_6_random_12_SystemRandom_8__urandom")]
pub unsafe extern "C" fn baml_random_system_random_random(
    worker: *mut OSWorker,
    argv: *const Value,
) -> *mut c_void {
    // `argv[0]` is `self`, `argv[1]` is `bytes`.
    let bytes = read_int(unsafe { arg(argv, 1) });
    unsafe {
        start_ready_async(worker, move |w| {
            let n = match byte_count(bytes) {
                Ok(n) => n,
                Err(msg) => {
                    throw_baml_panic(w, &msg);
                    return Err(());
                }
            };
            let mut buf = match try_alloc_zeroed(n) {
                Ok(buf) => buf,
                Err(msg) => {
                    throw_baml_panic(w, &msg);
                    return Err(());
                }
            };
            if let Err(e) = getrandom::getrandom(&mut buf) {
                throw_baml_panic(
                    w,
                    &format!("SystemRandom.random: system entropy unavailable: {e}"),
                );
                return Err(());
            }
            Ok(w.alloc_bytes(&buf))
        })
    }
}

/// `baml.random.SystemRandom._random_int(self) -> int throws never` (ASYNC)
#[unsafe(export_name = "__baml_rust_M_4_baml_1_6_random_12_SystemRandom_13__urandom_uint")]
pub unsafe extern "C" fn baml_random_system_random_random_int(
    worker: *mut OSWorker,
    _argv: *const Value,
) -> *mut c_void {
    unsafe {
        start_ready_async(worker, move |w| {
            let mut buf = [0u8; 8];
            if let Err(e) = getrandom::getrandom(&mut buf) {
                throw_baml_panic(
                    w,
                    &format!("SystemRandom.random_int: system entropy unavailable: {e}"),
                );
                return Err(());
            }
            Ok(Value::int(i64::from_le_bytes(buf)))
        })
    }
}

// ============================================================================
// Seedable PRNGs (`Xoshiro256PlusPlus`, `ChaCha20`)
// ============================================================================

macro_rules! impl_prng_exports {
    (
        class = $dotted_name:literal,
        rng = $rng:ty,
        new = ($new_fn:ident, $new_sym:literal),
        random = ($rand_fn:ident, $rand_sym:literal),
        random_int = ($rand_int_fn:ident, $rand_int_sym:literal)
    ) => {
        #[unsafe(export_name = $new_sym)]
        pub unsafe extern "C" fn $new_fn(
            worker: *mut OSWorker,
            argv: *const Value,
            out: *mut Value,
        ) {
            let w = unsafe { &mut *worker };
            let seed = unsafe { read_bytes_slice(arg(argv, 0)) }.unwrap_or(&[]);
            match seed_array(seed) {
                Ok(arr) => {
                    let rng = <$rng>::from_seed(arr);
                    let inst = alloc_baml_rust_class(w, $dotted_name, Mutex::new(rng));
                    unsafe { write_out(out, inst) };
                }
                Err(msg) => {
                    throw_baml_panic(w, &msg);
                    unsafe { write_out(out, Value::NULL) };
                }
            }
        }

        #[unsafe(export_name = $rand_sym)]
        pub unsafe extern "C" fn $rand_fn(
            worker: *mut OSWorker,
            argv: *const Value,
            out: *mut Value,
        ) {
            let w = unsafe { &mut *worker };
            let Some(rng) = (unsafe { read_baml_rust_class::<Mutex<$rng>>(arg(argv, 0)) }) else {
                throw_baml_panic(w, concat!($dotted_name, "._random: invalid rng handle"));
                unsafe { write_out(out, Value::NULL) };
                return;
            };
            let bytes = read_int(unsafe { arg(argv, 1) });
            let n = match byte_count(bytes) {
                Ok(n) => n,
                Err(msg) => {
                    throw_baml_panic(w, &msg);
                    unsafe { write_out(out, Value::NULL) };
                    return;
                }
            };
            let mut buf = match try_alloc_zeroed(n) {
                Ok(buf) => buf,
                Err(msg) => {
                    throw_baml_panic(w, &msg);
                    unsafe { write_out(out, Value::NULL) };
                    return;
                }
            };
            rng.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .fill_bytes(&mut buf);
            let val = w.alloc_bytes(&buf);
            unsafe { write_out(out, val) };
        }

        #[unsafe(export_name = $rand_int_sym)]
        pub unsafe extern "C" fn $rand_int_fn(
            worker: *mut OSWorker,
            argv: *const Value,
            out: *mut Value,
        ) {
            let w = unsafe { &mut *worker };
            let Some(rng) = (unsafe { read_baml_rust_class::<Mutex<$rng>>(arg(argv, 0)) }) else {
                throw_baml_panic(w, concat!($dotted_name, "._random_int: invalid rng handle"));
                unsafe { write_out(out, Value::NULL) };
                return;
            };
            let val = rng
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .next_u64()
                .cast_signed();
            unsafe { write_out(out, Value::int(val)) };
        }
    };
}

impl_prng_exports!(
    class = "random.Xoshiro256PlusPlus",
    rng = Xoshiro256PlusPlus,
    new = (
        baml_random_xoshiro256plusplus_new,
        "__baml_rust_M_4_baml_1_6_random_18_Xoshiro256PlusPlus_5__unew"
    ),
    random = (
        baml_random_xoshiro256plusplus_random,
        "__baml_rust_M_4_baml_1_6_random_18_Xoshiro256PlusPlus_8__urandom"
    ),
    random_int = (
        baml_random_xoshiro256plusplus_random_int,
        "__baml_rust_M_4_baml_1_6_random_18_Xoshiro256PlusPlus_13__urandom_uint"
    )
);

impl_prng_exports!(
    class = "random.ChaCha20",
    rng = ChaCha20Rng,
    new = (
        baml_random_chacha20_new,
        "__baml_rust_M_4_baml_1_6_random_8_ChaCha20_5__unew"
    ),
    random = (
        baml_random_chacha20_random,
        "__baml_rust_M_4_baml_1_6_random_8_ChaCha20_8__urandom"
    ),
    random_int = (
        baml_random_chacha20_random_int,
        "__baml_rust_M_4_baml_1_6_random_8_ChaCha20_13__urandom_uint"
    )
);
