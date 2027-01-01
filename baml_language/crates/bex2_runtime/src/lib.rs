#![allow(
    unsafe_code,
    clippy::cast_ptr_alignment,
    clippy::missing_safety_doc,
    clippy::float_cmp
)]

pub mod alloc_abi;
pub mod call;
pub mod cli_args;
#[cfg(not(stackless))]
pub mod cli_entry;
pub(crate) mod display;
pub mod dynamic;
#[cfg(stackless)]
pub mod embed;
pub mod graft;
#[cfg(any(target_family = "wasm", test))]
mod id_space;
pub mod json;
pub(crate) mod json_decode;
pub(crate) mod json_decode_extras;
pub mod json_encode;
pub mod json_text;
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
mod type_build;
mod value_walk;

pub use static_materialize::{MaterializedProgram, materialize_static_metadata};
