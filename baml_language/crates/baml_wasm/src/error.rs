//! Errors returned by the emitter.

/// An error found while planning, structuring, or encoding a module.
///
/// Most variants describe IR the lowering built incorrectly. `Internal`
/// means a check inside the emitter failed.
#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum EmitError {
    /// A derived pointer is live across a site that may collect or suspend.
    #[error(
        "function `{function}`: derived local {local} is live across the safepoint ending block {block}"
    )]
    DerivedLiveAcrossSite {
        /// The function.
        function: String,
        /// The local's index.
        local: u32,
        /// The block whose terminator is the site.
        block: usize,
    },
    /// The IR is malformed.
    #[error("function `{function}`, block {block}: {message}")]
    InvalidIr {
        /// The function.
        function: String,
        /// The block (or `usize::MAX` for function-level problems).
        block: usize,
        /// What is wrong.
        message: String,
    },
    /// A BAML function needs a frame but has no stack overflow action.
    #[error("function `{0}` has a frame but no stack overflow action")]
    MissingOverflowAction(String),
    /// A `Raw` function would need a frame.
    #[error("function `{function}` uses the raw ABI but needs a frame: {reason}")]
    FrameInRawFunction {
        /// The function.
        function: String,
        /// Why a frame would be needed.
        reason: String,
    },
    /// A function was declared but never defined.
    #[error("function `{0}` was declared but not defined")]
    Undefined(String),
    /// A function was defined twice or does not match its declaration.
    #[error("function `{function}`: {message}")]
    BadDefinition {
        /// The function.
        function: String,
        /// What is wrong.
        message: String,
    },
    /// `ModuleBases` violates a requirement.
    #[error("invalid module bases: {0}")]
    InvalidBases(String),
    /// The encoded module failed validation.
    #[error("module failed validation: {0}")]
    Validation(String),
    /// An internal consistency check failed.
    #[error("internal emitter error in `{function}`: {message}")]
    Internal {
        /// The function.
        function: String,
        /// What failed.
        message: String,
    },
}
