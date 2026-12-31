//! The boundary: a compiled BAML program as a shared library that any host
//! language calls through plain C functions (`baml_lib.h`).
//!
//! Data crosses as bytes in both directions (format 5: the crate README);
//! the host never touches BAML memory and never receives a pointer into it.
//!
//! Layout:
//!
//! ```text
//!  outer half                    runtime                 inner half
//!  abi.rs      C functions   ─┐                      ┌─ program.rs  type model
//!  library.rs  calls, events  ├─ engine.rs ──────────┤  describe.rs  JSON, digest
//!  deadline.rs scan.rs  ─────┘   runtime calls      ├─ manifest.rs  pack-time facts
//!                                                    ├─ decode.rs   bytes → values
//!                                                    ├─ encode.rs   values → bytes
//!                                                    ├─ handles.rs  handle table
//!                                                    ├─ hostvalue.rs host values
//!                                                    └─ hostfn.rs   host functions
//!  format.rs  byte-format primitives (shared)
//! ```
//!
//! The outer half talks to the runtime only through `engine.rs`, and to the
//! inner half through the functions each inner module names in its header.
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
pub mod handle_ops;
pub mod handles;
pub mod hostfn;
pub mod hostvalue;
pub mod library;
pub mod manifest;
pub mod program;
pub mod realized_types;
pub mod scan;
pub mod sysops;
