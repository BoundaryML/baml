//! Checks, at compile time, that the runtime's functions have the
//! signatures [`bex2_abi::runtime_functions`] declares for them.
//!
//! Compiled code calls these functions with arguments laid out as the list
//! says, with nothing in between to notice a disagreement. So each function
//! the list names is put in a field typed as the list says, which a function
//! of another signature does not fit.

use bex2_abi::runtime_functions::RuntimeFunctionPointers;
// The lint does not run on a test build.
#[cfg_attr(
    not(test),
    expect(
        clippy::wildcard_imports,
        reason = "the list names a function but not the module that defines it"
    )
)]
use bex2_scheduler::*;

// The lint does not run on a test build.
#[cfg_attr(
    not(test),
    expect(
        clippy::wildcard_imports,
        reason = "the list names a function but not the module that defines it"
    )
)]
use crate::{
    alloc_abi::*,
    native_abi::*,
    ops::*,
    reflect::{callable::*, package::*},
    resumable::*,
};

const _: RuntimeFunctionPointers = bex2_abi::runtime_function_pointers!();
