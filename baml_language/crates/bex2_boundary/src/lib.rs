//! The boundary: a compiled BAML program as a shared library that any host
//! language calls through plain C functions (`baml_lib.h`).
//!
//! Data crosses as bytes in both directions (format 5: the crate README);
//! the host never touches BAML memory and never receives a pointer into it.
//!
//! Layout (each file says which phase 1 track owns it):
//!
//! ```text
//!  outer half (track B)          seam                    inner half
//!  abi.rs      C functions   ─┐                      ┌─ program.rs  type model (A)
//!  library.rs  calls, events  ├─ engine.rs (B) ──────┤  describe.rs  JSON, digest (A)
//!  deadline.rs scan.rs  ─────┘   runtime calls      ├─ manifest.rs  pack-time facts (A)
//!                                                    ├─ decode.rs   bytes → values (C)
//!                                                    ├─ encode.rs   values → bytes (C)
//!                                                    ├─ handles.rs  handle table (C)
//!                                                    ├─ hostvalue.rs host values (C)
//!                                                    └─ hostfn.rs   host functions (phase 2)
//!  format.rs  byte-format primitives (shared, frozen)
//! ```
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
    clippy::missing_safety_doc,
    clippy::undocumented_unsafe_blocks
)]
#![cfg_attr(not(feature = "library"), allow(dead_code))]

#[cfg(feature = "library")]
pub mod abi;
pub mod deadline;
pub mod decode;
pub mod describe;
pub mod encode;
pub mod engine;
pub mod format;
pub mod handles;
pub mod hostfn;
pub mod hostvalue;
pub mod library;
pub mod manifest;
pub mod program;
pub mod scan;
#[cfg(target_arch = "aarch64")]
mod stack_switch;
