//! Where each thing of the runtime's that a scion's code may refer to is.
//!
//! Code compiled into an executable reaches these through the system
//! linker. Code in a scion cannot: it refers to each by a
//! [`RuntimeSymbol`], and [`runtime_symbol_address`] says where that is.
//! Nothing else refers to this table, so a program that never asks does not
//! carry it.
//!
//! The runtime's own functions are the ones [`bex2_abi::runtime_functions`]
//! declares. Each is held in a field typed as declared there, which a
//! function of another signature does not fit: compiled code calls these
//! with arguments laid out as the declaration says, with nothing in between
//! to notice a disagreement.

use bex2_abi::{CRoutine, RuntimeSymbol, runtime_functions::RuntimeFunctionPointers};
// The lint does not run on a test build.
#[cfg_attr(
    not(test),
    expect(
        clippy::wildcard_imports,
        reason = "a declaration names a function but not the module that defines it"
    )
)]
use bex2_scheduler::*;

#[cfg_attr(
    not(test),
    expect(
        clippy::wildcard_imports,
        reason = "a declaration names a function but not the module that defines it"
    )
)]
use crate::{
    alloc_abi::*,
    native_abi::*,
    ops::*,
    reflect::{callable::*, package::*},
    resumable::*,
};

/// Where `symbol` is.
pub fn runtime_symbol_address(symbol: RuntimeSymbol) -> usize {
    match symbol {
        RuntimeSymbol::Function(function) => RUNTIME_FUNCTIONS.address(function),
        RuntimeSymbol::CRoutine(routine) => c_routine(routine).addr(),
    }
}

static RUNTIME_FUNCTIONS: RuntimeFunctionPointers = bex2_abi::runtime_function_pointers!();

fn c_routine(routine: CRoutine) -> *const () {
    match routine {
        CRoutine::Memcmp => c::memcmp as *const (),
        CRoutine::Memcpy => c::memcpy as *const (),
        CRoutine::Memmove => c::memmove as *const (),
        CRoutine::Memset => c::memset as *const (),
        CRoutine::Ceil => c::ceil as *const (),
        CRoutine::Ceilf => c::ceilf as *const (),
        CRoutine::Floor => c::floor as *const (),
        CRoutine::Floorf => c::floorf as *const (),
        CRoutine::Fma => c::fma as *const (),
        CRoutine::Fmaf => c::fmaf as *const (),
        CRoutine::Nearbyint => c::nearbyint as *const (),
        CRoutine::Nearbyintf => c::nearbyintf as *const (),
        CRoutine::Trunc => c::trunc as *const (),
        CRoutine::Truncf => c::truncf as *const (),
    }
}

/// The C library's routines. Declared here because the `libc` crate declares
/// only some of them, and is not a dependency on every target.
mod c {
    use std::ffi::{c_int, c_void};

    unsafe extern "C" {
        pub(super) fn memcmp(a: *const c_void, b: *const c_void, len: usize) -> c_int;
        pub(super) fn memcpy(to: *mut c_void, from: *const c_void, len: usize) -> *mut c_void;
        pub(super) fn memmove(to: *mut c_void, from: *const c_void, len: usize) -> *mut c_void;
        pub(super) fn memset(to: *mut c_void, byte: c_int, len: usize) -> *mut c_void;
        pub(super) fn ceil(x: f64) -> f64;
        pub(super) fn ceilf(x: f32) -> f32;
        pub(super) fn floor(x: f64) -> f64;
        pub(super) fn floorf(x: f32) -> f32;
        pub(super) fn fma(x: f64, y: f64, z: f64) -> f64;
        pub(super) fn fmaf(x: f32, y: f32, z: f32) -> f32;
        pub(super) fn nearbyint(x: f64) -> f64;
        pub(super) fn nearbyintf(x: f32) -> f32;
        pub(super) fn trunc(x: f64) -> f64;
        pub(super) fn truncf(x: f32) -> f32;
    }
}

// Rust tests: the table is only reachable from Rust.
#[cfg(test)]
mod tests {
    use bex2_abi::{CRoutine, RuntimeFunctionId, RuntimeSymbol};

    use super::runtime_symbol_address;

    #[test]
    fn a_symbol_is_where_its_own_function_is() {
        let function = |name| RuntimeSymbol::Function(RuntimeFunctionId::from_name(name).unwrap());
        assert_eq!(
            runtime_symbol_address(function("baml_rt_alloc")),
            (crate::alloc_abi::baml_rt_alloc as *const ()).addr()
        );
        // The last one by number.
        assert_eq!(
            runtime_symbol_address(function("baml_rt_yield")),
            (bex2_scheduler::baml_rt_yield as *const ()).addr()
        );
        // The C library's own, and not another function of that signature.
        #[cfg(unix)]
        assert_eq!(
            runtime_symbol_address(RuntimeSymbol::CRoutine(CRoutine::Memcpy)),
            (libc::memcpy as *const ()).addr()
        );
    }
}
