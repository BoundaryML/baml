mod parser;
mod value;

pub use parser::{ParseOptions, parse};
pub use value::{CompletionState, Fixes, Value};

#[derive(Debug)]
pub enum JsonishError {
    DepthLimitReached,
    NoJsonObjectsFound,
    NoMarkdownBlocksFound,
    MismatchedBrackets,
    NoCollectionForToken(char),
    ParseFailed,
}

impl std::fmt::Display for JsonishError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::DepthLimitReached => {
                f.write_str("Depth limit reached. Likely a circular reference.")
            }
            Self::NoJsonObjectsFound => f.write_str("No JSON objects found"),
            Self::NoMarkdownBlocksFound => f.write_str("No markdown blocks found"),
            Self::MismatchedBrackets => f.write_str("Mismatched brackets"),
            Self::NoCollectionForToken(c) => write!(f, "No collection to consume token: {c:?}"),
            Self::ParseFailed => f.write_str("Failed to parse JSON"),
        }
    }
}

impl std::error::Error for JsonishError {}
