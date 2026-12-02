//! Clean-room AOT runtime for Cranelift-compiled BAML programs.
//!
//! `baml_runtime` is strictly isolated from the compiler, Salsa, `bex_*`,
//! `sys_*`, and `btel_*`. It depends only on `baml_runtime_abi` internally and
//! provides:
//! - A Cheney two-space copying garbage collector ([`heap`]) with stack-map
//!   walking, registered roots, and `StringSliceObject` settling.
//! - The pinned-register [`Mutator`] allocator and runtime state ([`mutator`]).
//! - C-ABI helpers for strings, arrays, maps, equality, type tests, open-world
//!   virtual dispatch, exceptions, and core I/O ([`ops`]).
//! - JSON parsing and serialization with custom BAML `FromJson`/`ToJson` hook
//!   support ([`json`]).
//! - Packed-executable CLI dispatch and C `main` entry ([`cli_entry`]).

#![allow(
    unsafe_code,
    clippy::cast_ptr_alignment,
    clippy::missing_safety_doc,
    clippy::float_cmp
)]

pub mod cli_entry;
pub mod heap;
pub mod json;
pub mod mutator;
pub mod ops;

pub use heap::{Heap, INITIAL_SPACE_SIZE, OWNED_GC_THRESHOLD, SPACE_PER_LIVE, StackMaps};
pub use mutator::Mutator;
