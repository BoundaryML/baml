use std::{convert::Infallible, fmt, sync::Arc};

use crate::encode::ArgumentError;

#[derive(Debug)]
#[non_exhaustive]
pub enum Error<E = Infallible> {
    Thrown {
        value: Box<E>,
        trace: Vec<String>,
        thrown: ThrownValue,
    },
    Runtime {
        class_name: Option<String>,
        message: String,
        trace: Vec<String>,
        thrown: ThrownValue,
    },
    Panic {
        class_name: Option<String>,
        message: String,
        trace: Vec<String>,
        thrown: ThrownValue,
    },
    Argument(ArgumentError),
    Decode(DecodeError),
    Sdk(SdkError),
    CalledSyncFromAsync,
}

impl<E: fmt::Debug> fmt::Display for Error<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Thrown { value, trace, .. } => {
                write!(f, "BAML function threw: {value:?}")?;
                write_trace(f, trace)
            }
            Error::Runtime {
                class_name,
                message,
                trace,
                ..
            } => {
                match class_name {
                    Some(name) => write!(f, "BAML error [{name}]: {message}")?,
                    None => write!(f, "BAML error: {message}")?,
                }
                write_trace(f, trace)
            }
            Error::Panic {
                class_name,
                message,
                trace,
                ..
            } => {
                match class_name {
                    Some(name) => write!(f, "BAML panic [{name}]: {message}")?,
                    None => write!(f, "BAML panic: {message}")?,
                }
                write_trace(f, trace)
            }
            Error::Argument(e) => write!(f, "BAML SDK could not send the call: {e}"),
            Error::Decode(e) => write!(f, "failed to decode BAML result: {e}"),
            Error::Sdk(e) => write!(f, "BAML SDK error: {e}"),
            Error::CalledSyncFromAsync => write!(
                f,
                "a blocking BAML function was called from inside an async runtime; \
                 call its async variant instead"
            ),
        }
    }
}

impl<E: fmt::Debug> std::error::Error for Error<E> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Thrown { thrown, .. }
            | Error::Runtime { thrown, .. }
            | Error::Panic { thrown, .. } => Some(thrown),
            Error::Argument(e) => Some(e),
            Error::Decode(e) => Some(e),
            Error::Sdk(e) => Some(e),
            Error::CalledSyncFromAsync => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ThrownValue(crate::dynamic::Value);

impl ThrownValue {
    pub(crate) fn new(value: crate::wire::BamlOutboundValue) -> Self {
        Self(crate::dynamic::Value::own(value))
    }

    pub fn value(&self) -> &crate::dynamic::Value {
        &self.0
    }
}

impl fmt::Display for ThrownValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0.class_name() {
            Some(name) => write!(f, "the thrown BAML `{name}` value"),
            None => write!(f, "the thrown BAML value"),
        }
    }
}

impl std::error::Error for ThrownValue {}

impl<E> From<ArgumentError> for Error<E> {
    fn from(e: ArgumentError) -> Self {
        Error::Argument(e)
    }
}

fn write_trace(f: &mut fmt::Formatter<'_>, trace: &[String]) -> fmt::Result {
    for line in trace {
        write!(f, "\n  {line}")?;
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum DecodeError {
    WrongType {
        expected: &'static str,
        got: &'static str,
    },
    MissingField {
        class: &'static str,
        field: &'static str,
    },
    FqnMismatch {
        expected: &'static str,
        got: String,
    },
    DeadHostHandle {
        key: u64,
    },
    HostCallableTypeMismatch {
        expected: &'static str,
    },
    UnknownEnumVariant {
        enum_fqn: &'static str,
        got: String,
    },
    InvalidBigint {
        len: usize,
    },
    NotJson {
        got: &'static str,
    },
    HandleClone,
    InvalidUnionOptionIndex {
        union: &'static str,
        index: u32,
        arm_count: usize,
    },
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DecodeError::WrongType { expected, got } => {
                write!(f, "expected {expected}, got wire variant {got}")
            }
            DecodeError::MissingField { class, field } => {
                write!(f, "class {class} is missing required field `{field}`")
            }
            DecodeError::FqnMismatch { expected, got } => {
                write!(f, "expected {expected}, got {got}")
            }
            DecodeError::UnknownEnumVariant { enum_fqn, got } => {
                write!(f, "enum {enum_fqn} has no variant `{got}`")
            }
            DecodeError::InvalidBigint { len } => {
                write!(f, "invalid bigint wire string ({len} bytes)")
            }
            DecodeError::NotJson { got } => {
                write!(f, "baml.json.json value has no serde_json form: {got}")
            }
            DecodeError::InvalidUnionOptionIndex {
                union,
                index,
                arm_count,
            } => write!(
                f,
                "union {union} selected option index {index}, but it has {arm_count} arms"
            ),
            DecodeError::HandleClone => {
                write!(f, "a handle the value holds could not be cloned")
            }
            DecodeError::DeadHostHandle { key } => {
                write!(
                    f,
                    "host-value handle {key} did not resolve to a live entry \
                     (bridge-lifetime bug)"
                )
            }
            DecodeError::HostCallableTypeMismatch { expected } => {
                write!(f, "host error is not the expected {expected}")
            }
        }
    }
}

impl std::error::Error for DecodeError {}

impl<E> From<DecodeError> for Error<E> {
    fn from(e: DecodeError) -> Self {
        Error::Decode(e)
    }
}

#[derive(Debug, Clone)]
pub struct SdkError {
    message: Arc<str>,
}

impl SdkError {
    pub fn new(message: impl fmt::Display) -> Self {
        Self {
            message: message.to_string().into(),
        }
    }
}

impl fmt::Display for SdkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for SdkError {}

impl<E> From<SdkError> for Error<E> {
    fn from(e: SdkError) -> Self {
        Error::Sdk(e)
    }
}
