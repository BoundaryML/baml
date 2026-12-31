use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum EmitError {
    #[error("invalid IR in `{function}` block {block}: {message}")]
    InvalidIr {
        function: String,
        block: usize,
        message: String,
    },
    #[error("derived pointer local {local} is live across safepoint in `{function}` block {block}")]
    DerivedPointerAcrossSafepoint {
        function: String,
        block: usize,
        local: u32,
    },
    #[error("GC verifier failed in `{function}` block {block}: {message}")]
    GcVerify {
        function: String,
        block: usize,
        message: String,
    },
    #[error("frame of `{function}` is {size} bytes, exceeding the {limit}-byte limit")]
    FrameTooLarge {
        function: String,
        size: u32,
        limit: u32,
    },
    #[error("module error: {0}")]
    Module(String),
    #[error("internal emitter error in `{function}`: {message}")]
    Internal { function: String, message: String },
    #[error("emitted wasm failed validation: {0}")]
    Validation(String),
}
