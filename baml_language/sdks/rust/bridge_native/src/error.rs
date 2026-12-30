//! Error surface of a generated SDK on the native back end.
//!
//! The shape follows `baml_bridge::Error`, so code written against a generated
//! SDK compiles with either back end: every generated function returns
//! `Result<T, Error<E>>`, where `E` is the Rust form of the function's BAML
//! `throws` contract. One variant is new, [`Error::Refused`]: the library
//! declined to run the call (or could not copy its result) and said why.
//!
//! How the library's call statuses map here:
//!
//! | Status | Error |
//! |---|---|
//! | Threw, value of the declared type | [`Error::Thrown`] |
//! | Threw, any other value | [`Error::Runtime`] |
//! | Panicked | [`Error::Panic`] |
//! | Cancelled | [`Error::Panic`] with class `baml.panics.Cancelled` |
//! | TimedOut | [`Error::Panic`] with class `baml.panics.Timeout` |
//! | Refused | [`Error::Refused`] with the library's message |
//! | Exited | the process exits with the code, as with today's back end |

use std::{convert::Infallible, fmt, sync::Arc};

use super::value::Value;

/// Error type of a generated BAML function, generic over the function's
/// declared `throws` type.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error<E = Infallible> {
    /// A value thrown by BAML code, decoded as the function's declared
    /// `throws` type.
    Thrown {
        /// The thrown BAML value.
        value: Box<E>,
        /// BAML stack-trace lines, outermost first. The native library
        /// reports no trace yet, so this is empty.
        trace: Vec<String>,
        /// The thrown value as the library sent it.
        thrown: ThrownValue,
    },
    /// A thrown value that is not the declared throws type.
    Runtime {
        /// Qualified name of the thrown value's class, when it was an instance.
        class_name: Option<String>,
        /// The value's `message` field, the string it is, or a short rendering.
        message: String,
        /// BAML stack-trace lines (empty on the native back end).
        trace: Vec<String>,
        /// The thrown value as the library sent it.
        thrown: ThrownValue,
    },
    /// A BAML panic, a cancelled call or a call that ran out of time.
    Panic {
        /// Qualified name of the panic value's class (`baml.panics.UserPanic`,
        /// `baml.panics.Cancelled`, ...), when there is one.
        class_name: Option<String>,
        /// The panic message.
        message: String,
        /// BAML stack-trace lines (empty on the native back end).
        trace: Vec<String>,
        /// The panic value as the library sent it.
        thrown: ThrownValue,
    },
    /// An argument could not be written in the library's byte format.
    Argument(ArgumentError),
    /// The library returned bytes the declared Rust type cannot hold: the
    /// SDK and the library come from different builds of the program.
    Decode(DecodeError),
    /// The library could not be loaded or does not match this SDK.
    Sdk(SdkError),
    /// Kept for source compatibility with `baml_bridge::Error`. The native
    /// back end never returns it: a `_sync` function runs on the calling
    /// thread and is safe to call from async code.
    CalledSyncFromAsync,
    /// The library did not run the call (bad arguments, too many calls in
    /// flight, a deadline, a function that waits on a platform that cannot
    /// switch tasks), or ran it but could not copy its result.
    Refused {
        /// The library's message.
        message: String,
    },
}

impl<E: fmt::Debug> fmt::Display for Error<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Thrown { value, trace, .. } => {
                write!(f, "BAML function threw: {value:?}")?;
                for line in trace {
                    write!(f, "\n{line}")?;
                }
                Ok(())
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
                for line in trace {
                    write!(f, "\n{line}")?;
                }
                Ok(())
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
                for line in trace {
                    write!(f, "\n{line}")?;
                }
                Ok(())
            }
            Error::Argument(e) => write!(f, "BAML SDK could not send the call: {e}"),
            Error::Decode(e) => write!(f, "failed to decode BAML result: {e}"),
            Error::Sdk(e) => write!(f, "BAML SDK error: {e}"),
            Error::CalledSyncFromAsync => write!(
                f,
                "a blocking BAML function was called from inside an async runtime"
            ),
            Error::Refused { message } => write!(f, "the BAML library refused the call: {message}"),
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
            Error::CalledSyncFromAsync | Error::Refused { .. } => None,
        }
    }
}

impl<E> From<ArgumentError> for Error<E> {
    fn from(e: ArgumentError) -> Self {
        Error::Argument(e)
    }
}

impl<E> From<DecodeError> for Error<E> {
    fn from(e: DecodeError) -> Self {
        Error::Decode(e)
    }
}

impl<E> From<SdkError> for Error<E> {
    fn from(e: SdkError) -> Self {
        Error::Sdk(e)
    }
}

/// The value a BAML call threw or panicked with, decoded from the library's
/// self-describing form.
#[derive(Debug, Clone, PartialEq)]
pub struct ThrownValue {
    value: Arc<Value>,
    /// The call ended `Panicked` (or `Cancelled`, `TimedOut`), not `Threw`.
    panic: bool,
    message: Arc<str>,
    /// The panic as the library wrote it (self-describing), passed back
    /// unchanged by a callback that forwards it.
    bytes: Option<Arc<[u8]>>,
}

impl ThrownValue {
    pub(crate) fn new(value: Value) -> Self {
        let message = value.message().into();
        Self {
            value: Arc::new(value),
            panic: false,
            message,
            bytes: None,
        }
    }

    pub(crate) fn panic(value: Value, message: &str) -> Self {
        Self {
            value: Arc::new(value),
            panic: true,
            message: message.into(),
            bytes: None,
        }
    }

    pub(crate) fn with_bytes(mut self, bytes: &[u8]) -> Self {
        self.bytes = Some(bytes.into());
        self
    }

    pub(crate) fn bytes(&self) -> Option<&[u8]> {
        self.bytes.as_deref()
    }

    pub fn value(&self) -> &Value {
        &self.value
    }

    /// Whether BAML panicked (a callback that forwards it panics too).
    pub fn is_panic(&self) -> bool {
        self.panic
    }

    pub(crate) fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for ThrownValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.value.class_name() {
            Some(name) => write!(f, "the thrown BAML `{name}` value"),
            None => write!(f, "the thrown BAML value"),
        }
    }
}

impl std::error::Error for ThrownValue {}

/// Why a value could not be written in the library's byte format.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum EncodeError {
    /// The value nests deeper than the library reads (256 levels).
    TooDeep {
        /// The nesting limit.
        limit: usize,
    },
    /// The value names a class or enum the loaded library does not list.
    UnknownType {
        /// The qualified type name.
        name: &'static str,
    },
    /// A length does not fit the format's 32-bit counts.
    TooLong,
    /// The value is of a class or enum the loaded library defines
    /// differently than the SDK was generated for.
    TypeMismatch {
        /// Which type, and how it differs.
        reason: String,
    },
    /// A dynamic [`Value`] does not fit the type of the place
    /// it is sent to.
    WrongValue {
        /// The type the place has.
        expected: String,
    },
}

impl fmt::Display for EncodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EncodeError::TooDeep { limit } => {
                write!(f, "the value nests deeper than {limit} levels")
            }
            EncodeError::UnknownType { name } => {
                write!(f, "the loaded library does not list the type `{name}`")
            }
            EncodeError::TooLong => write!(f, "a string, list or map is longer than 2^32 - 1"),
            EncodeError::TypeMismatch { reason } => write!(f, "{reason}"),
            EncodeError::WrongValue { expected } => {
                write!(f, "the value does not fit the type `{expected}`")
            }
        }
    }
}

impl std::error::Error for EncodeError {}

/// An argument that could not be encoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArgumentError {
    /// The parameter the argument fills.
    pub name: String,
    /// Why it could not be encoded.
    pub error: EncodeError,
}

impl fmt::Display for ArgumentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "argument `{}`: {}", self.name, self.error)
    }
}

impl std::error::Error for ArgumentError {}

/// Bytes from the library that do not match the type the SDK expects.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum DecodeError {
    /// The bytes ended early.
    Truncated,
    /// Bytes were left after the value.
    TrailingBytes {
        /// How many.
        count: usize,
    },
    /// A byte that must be 0 or 1 held something else.
    InvalidBool {
        /// The byte.
        byte: u8,
    },
    /// A string was not UTF-8.
    InvalidUtf8,
    /// An enum value's index is past the variants the SDK knows.
    UnknownEnumVariant {
        /// The enum's qualified name.
        enum_fqn: &'static str,
        /// What arrived (`#<index>`).
        got: String,
    },
    /// A union's member index is past the members the SDK knows.
    InvalidUnionOptionIndex {
        /// The generated union type.
        union: &'static str,
        /// The index that arrived.
        index: u32,
        /// How many members the SDK knows.
        arm_count: usize,
    },
    /// A self-describing value had a tag this SDK does not read.
    UnknownTag {
        /// The tag.
        tag: u8,
    },
    /// A self-describing value names a type id the library does not list.
    UnknownTypeId {
        /// The id.
        id: u32,
    },
    /// The value nests deeper than the format allows (256 levels).
    TooDeep,
    /// A value of another type than the one expected.
    WrongType {
        /// What was expected.
        expected: &'static str,
        /// What arrived.
        got: &'static str,
    },
    /// A class or enum of another name than the one expected.
    FqnMismatch {
        /// What was expected.
        expected: &'static str,
        /// The qualified name that arrived.
        got: String,
    },
    // The variants below carry the names `baml_bridge::DecodeError` has, so
    // code that matches on them compiles on both back ends. The native back
    // end never returns them: classes cross by position (no missing field),
    // bigints as bytes, and there are no handles or `json` yet.
    /// Not returned by the native back end.
    MissingField {
        /// Expected class.
        class: &'static str,
        /// Missing field.
        field: &'static str,
    },
    /// Not returned by the native back end.
    InvalidBigint {
        /// Length of the offending value.
        len: usize,
    },
    /// A `json` value that has no JSON form (a `bigint` outside
    /// `i64`/`u64`, a non-finite float, a class, bytes, a handle, ...).
    NotJson {
        /// What arrived instead.
        got: &'static str,
    },
    /// Not returned by the native back end.
    HandleClone,
    /// A value of a class or enum the loaded library defines differently
    /// than the SDK was generated for (it is never read as the SDK's type).
    /// A `baml.host.Value` token this process does not hold (it was let go,
    /// or another host sent it).
    DeadHostValue { token: u64 },
    TypeMismatch {
        /// Which type, and how it differs.
        reason: String,
    },
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DecodeError::Truncated => write!(f, "the bytes ended early"),
            DecodeError::TrailingBytes { count } => {
                write!(f, "{count} bytes were left after the value")
            }
            DecodeError::InvalidBool { byte } => write!(f, "a bool byte held {byte}"),
            DecodeError::InvalidUtf8 => write!(f, "a string was not UTF-8"),
            DecodeError::UnknownEnumVariant { enum_fqn, got } => {
                write!(f, "enum {enum_fqn} has no variant `{got}`")
            }
            DecodeError::InvalidUnionOptionIndex {
                union,
                index,
                arm_count,
            } => write!(
                f,
                "union {union} selected member {index}, but it has {arm_count} members"
            ),
            DecodeError::UnknownTag { tag } => write!(f, "unknown value tag {tag}"),
            DecodeError::UnknownTypeId { id } => write!(f, "unknown type id {id}"),
            DecodeError::TooDeep => write!(f, "the value nests deeper than 256 levels"),
            DecodeError::WrongType { expected, got } => write!(f, "expected {expected}, got {got}"),
            DecodeError::FqnMismatch { expected, got } => {
                write!(f, "expected {expected}, got {got}")
            }
            DecodeError::MissingField { class, field } => {
                write!(f, "class {class} is missing required field `{field}`")
            }
            DecodeError::InvalidBigint { len } => write!(f, "invalid bigint ({len} bytes)"),
            DecodeError::NotJson { got } => write!(f, "value has no JSON form: {got}"),
            DecodeError::HandleClone => write!(f, "a handle the value holds could not be cloned"),
            DecodeError::DeadHostValue { token } => {
                write!(
                    f,
                    "host value token {token} names no value this process holds"
                )
            }
            DecodeError::TypeMismatch { reason } => write!(f, "{reason}"),
        }
    }
}

impl std::error::Error for DecodeError {}

/// A failure at the SDK boundary: the library could not be loaded, did not
/// start, or does not match this SDK. `Clone` so a failed load is stored once
/// and returned from every call.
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
