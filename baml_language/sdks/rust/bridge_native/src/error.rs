//! Error surface of a generated SDK on the native back end.
//!
//! Every generated function returns `Result<T, Error<E>>`, where `E` is the
//! Rust form of the function's BAML `throws` contract.
//!
//! The variants follow the `baml_bridge::Error` of BAML 0.28 and earlier, with
//! two differences. [`Error::Refused`] is new: the library declined to run the
//! call (or could not copy its result) and said why. `CalledSyncFromAsync` is
//! gone because this back end never returned it; delete any match arm for it.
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
//! | Exited | the process exits with the code |

use std::{convert::Infallible, fmt, sync::Arc};

use super::{realized_ty::RealizedTy, value::Value};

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
    /// The library did not run the call (bad arguments, too many calls in
    /// flight, a deadline, a function that waits on a platform that cannot
    /// switch tasks), or ran it but could not copy its result.
    Refused {
        /// The library's message.
        message: String,
    },
    /// A Bridge3 handle operation failed (stale handle, index out of bounds,
    /// key not found, type mismatch, etc.).
    Handle(HandleError),
}

impl<E> Error<E> {
    /// Returns `true` when this error indicates a stale or released handle.
    pub fn is_stale_handle(&self) -> bool {
        matches!(self, Error::Handle(HandleError::StaleHandle { .. }))
    }
}

/// Errors returned by Bridge3 handle operations (`field_get`, `list_get`,
/// `map_get`, `tuple_get`, etc.).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum HandleError {
    /// The handle is unknown, already released, or invalidated by runtime shutdown.
    StaleHandle { handle_id: u64, message: String },
    /// A list or tuple index/range was out of bounds.
    IndexOutOfBounds { message: String },
    /// A map key was not found.
    KeyNotFound { message: String },
    /// The handle's runtime type did not match the expected type or field type.
    TypeMismatch { message: String },
    /// The requested field was not found on the instance.
    FieldNotFound { message: String },
    /// The operation is not valid on this handle kind or state.
    InvalidOperation { message: String },
    /// The BAML library has not been initialized or has been shut down.
    RuntimeShutdown { message: String },
    /// Another error code returned by a handle C ABI function.
    Unknown { code: i32, message: String },
}

impl fmt::Display for HandleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HandleError::StaleHandle { handle_id, message } => {
                if message.is_empty() {
                    write!(f, "stale or released BAML handle {handle_id}")
                } else {
                    write!(f, "stale or released BAML handle {handle_id}: {message}")
                }
            }
            HandleError::IndexOutOfBounds { message } => {
                write!(f, "index out of bounds: {message}")
            }
            HandleError::KeyNotFound { message } => write!(f, "key not found: {message}"),
            HandleError::TypeMismatch { message } => write!(f, "type mismatch: {message}"),
            HandleError::FieldNotFound { message } => write!(f, "field not found: {message}"),
            HandleError::InvalidOperation { message } => write!(f, "invalid operation: {message}"),
            HandleError::RuntimeShutdown { message } => {
                if message.is_empty() {
                    write!(f, "BAML library is not initialized or has shut down")
                } else {
                    write!(f, "BAML library shut down: {message}")
                }
            }
            HandleError::Unknown { code, message } => {
                write!(f, "BAML handle operation failed (code {code}): {message}")
            }
        }
    }
}

impl std::error::Error for HandleError {}

impl<E> From<HandleError> for Error<E> {
    fn from(e: HandleError) -> Self {
        Error::Handle(e)
    }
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
            Error::Refused { message } => write!(f, "the BAML library refused the call: {message}"),
            Error::Handle(e) => write!(f, "BAML handle error: {e}"),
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
            Error::Handle(e) => Some(e),
            Error::Refused { .. } => None,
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
#[derive(Debug, Clone)]
struct ThrownValueInner {
    value: Value,
    /// The call ended `Panicked` (or `Cancelled`, `TimedOut`), not `Threw`.
    panic: bool,
    message: Box<str>,
    /// The panic as the library wrote it (self-describing), passed back
    /// unchanged by a callback that forwards it.
    bytes: Option<Box<[u8]>>,
    /// Live handle when the thrown value crossed in ref mode (`TAG_REF_HANDLE`).
    ref_handle: Option<(
        super::handles::ObjectHandle,
        u8,
        u32,
        Option<Arc<RealizedTy>>,
    )>,
}

#[derive(Debug, Clone)]
pub struct ThrownValue(Arc<ThrownValueInner>);

impl PartialEq for ThrownValue {
    fn eq(&self, other: &Self) -> bool {
        self.0.value == other.0.value
            && self.0.panic == other.0.panic
            && self.0.message == other.0.message
            && self.0.bytes == other.0.bytes
    }
}

impl ThrownValue {
    pub(crate) fn new(value: Value) -> Self {
        let message = value.message().into();
        Self(Arc::new(ThrownValueInner {
            value,
            panic: false,
            message,
            bytes: None,
            ref_handle: None,
        }))
    }

    pub(crate) fn panic(value: Value, message: &str) -> Self {
        Self(Arc::new(ThrownValueInner {
            value,
            panic: true,
            message: message.into(),
            bytes: None,
            ref_handle: None,
        }))
    }

    pub(crate) fn with_bytes(mut self, bytes: &[u8]) -> Self {
        Arc::make_mut(&mut self.0).bytes = Some(bytes.into());
        self
    }

    pub(crate) fn with_ref_handle(
        mut self,
        handle: super::handles::ObjectHandle,
        kind: u8,
        type_id: u32,
        realized_ty: Option<Arc<RealizedTy>>,
    ) -> Self {
        Arc::make_mut(&mut self.0).ref_handle = Some((handle, kind, type_id, realized_ty));
        self
    }

    /// Concrete [`RealizedTy`] of a thrown ref-mode handle, when available.
    pub fn realized_ty(&self) -> Option<&RealizedTy> {
        self.0
            .ref_handle
            .as_ref()
            .and_then(|(_, _, _, ty)| ty.as_deref())
    }

    /// Attempts to downcast a thrown ref-mode handle to a concrete handle type
    /// (for example `InvalidAge` or `Box<i64>`).
    pub fn downcast<T: super::handles::RefObject + super::codec::BamlType>(&self) -> Option<T> {
        let (handle, kind, type_id, realized_ty) = self.0.ref_handle.as_ref()?;
        if *kind != T::expected_handle_kind() {
            return None;
        }
        if let Some(actual) = realized_ty.as_deref() {
            if !T::matches_handle_ty(handle.linked(), actual) {
                return None;
            }
        } else if let Some(expected_name) = T::expected_type_name() {
            let actual_name = handle.linked().described(*type_id)?.qualified.as_str();
            if actual_name != expected_name {
                return None;
            }
        }
        T::from_object_handle(handle.clone()).ok()
    }

    pub(crate) fn bytes(&self) -> Option<&[u8]> {
        self.0.bytes.as_deref()
    }

    pub fn value(&self) -> &Value {
        &self.0.value
    }

    /// Whether BAML panicked (a callback that forwards it panics too).
    pub fn is_panic(&self) -> bool {
        self.0.panic
    }

    pub(crate) fn message(&self) -> &str {
        &self.0.message
    }
}

impl fmt::Display for ThrownValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0.value.class_name() {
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
