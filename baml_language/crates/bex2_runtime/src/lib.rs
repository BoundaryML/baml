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
