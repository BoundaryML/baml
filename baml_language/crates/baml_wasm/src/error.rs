//! Errors returned by the WebAssembly emitter and validator.

use thiserror::Error;

/// An error while validating, planning, structuring, or encoding a wasm module.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum EmitError {
    /// Function IR broke a precondition (missing terminator, invalid local/block, etc.).
    #[error("invalid IR in `{function}` block {block}: {message}")]
    InvalidIr {
        function: String,
        block: usize,
        message: String,
    },
    /// A derived pointer was live across a collecting or suspending safepoint.
    #[error("derived pointer local {local} is live across safepoint in `{function}` block {block}")]
    DerivedPointerAcrossSafepoint {
        function: String,
        block: usize,
        local: u32,
    },
    /// Compile-time GC-root verification caught a soundness violation.
    #[error("GC verifier failed in `{function}` block {block}: {message}")]
    GcVerify {
        function: String,
        block: usize,
        message: String,
    },
    /// A function's frame exceeds `bex2_heap_types::site_table::MAX_FRAME_SIZE`.
    #[error("frame of `{function}` is {size} bytes, exceeding the {limit}-byte limit")]
    FrameTooLarge {
        function: String,
        size: u32,
        limit: u32,
    },
    /// Module-level build error (invalid base, duplicate export, etc.).
    #[error("module error: {0}")]
    Module(String),
    /// Internal invariant violated during structuring or encoding.
    #[error("internal emitter error in `{function}`: {message}")]
    Internal { function: String, message: String },
    /// `wasmparser` rejected the emitted bytes.
    #[error("emitted wasm failed validation: {0}")]
    Validation(String),
}
