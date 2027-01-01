use std::fmt;

use thiserror::Error;

/// Error returned by the BAML native/WASM build, link, and manifest pipeline.
#[derive(Debug, Error)]
pub enum BuildError {
    #[error("{0}")]
    Message(String),
    #[error("{context}: {source}")]
    Context {
        context: String,
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

impl BuildError {
    pub fn msg(message: impl Into<String>) -> Self {
        Self::Message(message.into())
    }

    pub fn with_source(
        context: impl Into<String>,
        source: impl std::error::Error + Send + Sync + 'static,
    ) -> Self {
        Self::Context {
            context: context.into(),
            source: Box::new(source),
        }
    }

    pub fn context(self, context: impl Into<String>) -> Self {
        Self::Context {
            context: context.into(),
            source: Box::new(self),
        }
    }
}

pub type Result<T, E = BuildError> = std::result::Result<T, E>;

pub(crate) trait ResultExt<T> {
    fn context<C: fmt::Display>(self, context: C) -> Result<T>;
    fn with_context<C: fmt::Display, F: FnOnce() -> C>(self, f: F) -> Result<T>;
}

impl<T, E> ResultExt<T> for std::result::Result<T, E>
where
    E: std::error::Error + Send + Sync + 'static,
{
    fn context<C: fmt::Display>(self, context: C) -> Result<T> {
        self.map_err(|source| BuildError::with_source(context.to_string(), source))
    }

    fn with_context<C: fmt::Display, F: FnOnce() -> C>(self, f: F) -> Result<T> {
        self.map_err(|source| BuildError::with_source(f().to_string(), source))
    }
}

macro_rules! build_err {
    ($($arg:tt)*) => {
        $crate::BuildError::msg(format!($($arg)*))
    };
}
pub(crate) use build_err;

macro_rules! bail {
    ($($arg:tt)*) => {
        return Err($crate::error::build_err!($($arg)*))
    };
}
pub(crate) use bail;
