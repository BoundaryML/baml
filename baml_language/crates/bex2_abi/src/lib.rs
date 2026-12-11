//! C-ABI runtime structures, pinned byte offsets, Borsh static program metadata,
//! and the shared [`Runtime`] / [`OSWorker`] types layered cleanly on top of
//! `bex2_heap_types` and `bex2_heap`.

#![allow(unsafe_code, clippy::cast_ptr_alignment, clippy::missing_safety_doc)]

pub mod abi;
pub mod exceptions;
pub mod layout;
pub mod program_descriptor;
pub mod static_meta;
pub mod worker;

/// The site table format, for the wasm emitter (see [`bex2_heap_types::site_table`]).
pub use bex2_heap_types::site_table;

pub use abi::*;
pub use exceptions::*;
pub use layout::*;
pub use program_descriptor::*;
pub use static_meta::*;
pub use worker::*;
