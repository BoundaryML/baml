//! The boundary: a compiled BAML program as a shared library that any host
//! language calls through plain C functions.
//!
//! Data crosses as bytes in both directions (format: the crate README); the host
//! never touches BAML memory and never receives a pointer into it. The C API
//! is declared in `baml_lib.h`.
//!
//! ```text
//!  host thread                          library (bex2 runtime + its workers)
//!  encode arguments → bytes
//!  baml_lib_call(id, bytes)  ────────▶  copy bytes, queue a task      → call id
//!                                       worker: decode into task.root_args
//!                                       worker: run the BAML function
//!                                       worker: encode result → bytes
//!  wake fd readable          ◀────────  event queued
//!  baml_lib_next_event(buf)  ────────▶  copy bytes out
//! ```
//!
//! `baml_lib_call_sync` runs the call on the calling thread through an idle
//! guest worker until it finishes or first waits; a call that waits finishes
//! on a library worker while the host thread blocks.
//!
//! The `baml_lib_*` symbols exist only with the `library` feature, which
//! `baml pack --native --shared` links against the program object.

#![allow(
    unsafe_code,
    unreachable_pub,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::cast_ptr_alignment,
    clippy::missing_safety_doc
)]
// Without `library`, only the codec's unit tests use the modules.
#![cfg_attr(not(feature = "library"), allow(dead_code))]

#[cfg(feature = "library")]
pub mod abi;
mod deadline;
mod decode;
mod encode;
mod format;
mod handles;
// Host functions wait for their reply, which needs task switching (aarch64).
#[cfg_attr(not(target_arch = "aarch64"), allow(dead_code, unused_imports))]
mod hostfn;
mod hostvalue;
mod library;
mod program;
mod scan;
#[cfg(target_arch = "aarch64")]
mod stack_switch;
