//! WebAssembly runtime archive (`libbex2_wasm_runtime.a`) for `wasm32-unknown-unknown`.
//!
//! Under Option A linking, `baml-lld -flavor wasm --gc-sections` links:
//!   `program.o` + `[libbaml_native_umbrella.a]` + `libstd_*.a` (only reachable) + `libbex2_wasm_runtime.a`
//!
//! This crate owns:
//! - All `baml_wasm_*` host entry points (`init`, `program_descriptor`,
//!   `register_program`, `program_info`, `call`, `poll`, `tick`, `alloc`, `free`,
//!   `complete`, `last_error`, `panic_message`).
//! - The sole `#[global_allocator]` (`RecordingAlloc`) and panic hook for the
//!   linked module, without forcing any `std_*` crate into the archive.
//!
//! On non-wasm targets this crate only exposes the shared [`status`] constants so
//! native workspace builds and unit tests remain unaffected.

#[cfg(target_family = "wasm")]
mod exports;

/// Return codes of the host entry points (`baml_wasm_*`).
pub mod status {
    /// Success.
    pub const OK: i32 = 0;
    /// The call is still running (`baml_wasm_poll`).
    pub const PENDING: i32 = 0;
    /// The call finished (`baml_wasm_poll`).
    pub const DONE: i32 = 1;
    /// The driver returned with tasks still ready (`baml_wasm_tick`).
    pub const YIELDED: i32 = 1;
    /// Unknown handle or no error recorded.
    pub const NOT_FOUND: i32 = -1;
    /// Invalid argument, configuration, or descriptor; see `baml_wasm_last_error`.
    pub const INVALID: i32 = -6;
    /// Wrong lifecycle state (e.g. second init/register, or call before register).
    pub const BUSY: i32 = -7;
    /// The runtime could not allocate a result buffer.
    pub const NO_MEMORY: i32 = -9;
}

/// Complete list of wasm exports required from `libbex2_wasm_runtime.a` when
/// linking with `baml-lld -flavor wasm --gc-sections`.
pub const REQUIRED_EXPORTS: &[&str] = &[
    "baml_wasm_init",
    "baml_wasm_program_descriptor",
    "baml_wasm_register_program",
    "baml_wasm_program_info",
    "baml_wasm_call",
    "baml_wasm_poll",
    "baml_wasm_discard",
    "baml_wasm_tick",
    "baml_wasm_last_error",
    "baml_wasm_panic_message",
    "baml_wasm_alloc",
    "baml_wasm_free",
    "baml_wasm_complete",
];
