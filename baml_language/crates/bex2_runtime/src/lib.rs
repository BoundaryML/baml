//! Clean-room AOT runtime (`libbex2_runtime.a`) for Cranelift and WebAssembly
//! compiled BAML programs.
//!
//! Depends internally on `bex2_heap_types`, `bex2_heap`, `bex2_abi`, `baml_type`,
//! and `bex2_scheduler` (100% Tokio-free), and exports:
//! - Cross-platform C-ABI allocation, GC, and safepoint/overflow entrypoints ([`alloc_abi`]).
//! - Wait-free `ArrayObject`, epoch seqlock `MapObject`, `SmallString`/`String`/`StringSlice`,
//!   non-moving `BytesObject`, two's-complement `BigIntObject`, equality, type tests,
//!   open-world virtual dispatch, exceptions, and core I/O ([`ops`]).
//! - JSON parsing and serialization with custom BAML hooks ([`json`]).
//! - Packed-executable CLI dispatch and optional C `main` entry (`cli_entry`, stackful
//!   builds only), and the embedding API of the stackless model (`embed`).
//! - The output writer for `print`/`eprintln` ([`output`]).
//! - Static metadata materialization and BEP-092 C-ABI runtime hooks ([`native_abi`], [`static_materialize`]).

#![allow(
    unsafe_code,
    clippy::cast_ptr_alignment,
    clippy::missing_safety_doc,
    clippy::float_cmp
)]

pub mod alloc_abi;
#[cfg(not(stackless))]
pub mod cli_entry;
pub mod dynamic;
#[cfg(stackless)]
pub mod embed;
#[cfg(stackless)]
pub mod embed_json;
pub mod graft;
pub mod json;
pub(crate) mod json_stream;
#[cfg(not(target_family = "wasm"))]
mod macro_pipe;
pub mod native_abi;
pub(crate) mod native_stack;
pub mod ops;
pub mod output;
pub mod reflect;
pub mod resumable;
pub mod runtime_compile;
pub mod runtime_symbols;
pub mod static_materialize;
pub mod trace;

pub use static_materialize::{MaterializedProgram, materialize_static_metadata};
