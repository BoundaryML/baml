use thiserror::Error;

use crate::{
    BinOp, CmpOp, SysOpErrorCategory, UnaryOp, Value,
    types::{ObjectType, Type},
};

#[derive(Debug, Error, PartialEq, Clone)]
pub enum VmPanic {
    #[error("division by zero: {left:?} / {right:?}")]
    DivisionByZero { left: Value, right: Value },

    #[error("index out of bounds: {index} of {length}")]
    IndexOutOfBounds { index: i64, length: usize },

    #[error("invalid field access: field {field_index} of {field_count}")]
    InvalidFieldAccess {
        field_index: usize,
        field_count: usize,
    },

    #[error("key not found in map")]
    MapKeyNotFound,

    #[error("stack overflow")]
    StackOverflow,

    #[error("assertion failed")]
    AssertionFailed,

    #[error("unreachable code executed")]
    Unreachable,

    #[error("operation cancelled")]
    Cancelled,

    #[error("baml.sys.panic: {message}")]
    UserPanic { message: String },

    #[error("baml.sys.exit({code})")]
    Exit { code: i64 },

    #[error("memory allocation failed: {message}")]
    AllocFailure { message: String },

    #[error("host resource '{resource}' unavailable: {message}")]
    HostUnavailable { resource: String, message: String },

    #[error("negative bit shift: {message}")]
    NegativeBitShift { message: String },

    #[error("host contract violation: {message} [class={class_name:?}, lang={language:?}]")]
    HostContractViolation {
        message: String,
        class_name: Option<String>,
        language: Option<String>,
    },
}

#[derive(Debug, Error, PartialEq, Clone)]
pub enum VmBamlError {
    #[error("invalid argument: {message}")]
    InvalidArgument { message: String },

    #[error("parse error: {message}")]
    ParseError { message: String },

    #[error("I/O error: {message}")]
    Io { message: String },

    #[error("timeout: {message}")]
    Timeout {
        message: String,
        duration: Option<std::time::Duration>,
        timeout_type: String,
    },

    #[error("unsupported: {message}")]
    Unsupported { message: String },

    #[error("access error: {message}")]
    AccessError { message: String },

    #[error("render prompt: {message}")]
    RenderPrompt { message: String },

    #[error("LLM client error: {message}")]
    LlmClient { message: String },

    #[error("host callable error: {message} [class={class_name}, lang={language:?}]")]
    HostCallable {
        class_name: String,
        message: String,
        traceback: Option<String>,
        language: Option<String>,
        handle: std::sync::Arc<bex_resource_types::HostValueArc>,
    },
}

impl VmBamlError {
    pub fn category(&self) -> SysOpErrorCategory {
        match self {
            Self::InvalidArgument { .. } => SysOpErrorCategory::InvalidArgument,
            Self::ParseError { .. } => SysOpErrorCategory::ParseError,
            Self::Io { .. } => SysOpErrorCategory::Io,
            Self::Timeout { .. } => SysOpErrorCategory::Timeout,
            Self::Unsupported { .. } => SysOpErrorCategory::Unsupported,
            Self::AccessError { .. } => SysOpErrorCategory::AccessError,
            Self::RenderPrompt { .. } => SysOpErrorCategory::RenderPrompt,
            Self::LlmClient { .. } => SysOpErrorCategory::LlmClient,
            Self::HostCallable { .. } => SysOpErrorCategory::HostCallable,
        }
    }
}

#[derive(Debug, Error, PartialEq, Clone)]
pub enum VmInternalError {
    #[error(transparent)]
    FunctionIdExhausted(#[from] btel_types::FunctionIdExhausted),

    #[error(transparent)]
    InvalidProgram(#[from] crate::types::InvalidProgram),

    #[error("invalid argument count: expected {expected}, got {got}")]
    InvalidArgumentCount { expected: usize, got: usize },

    #[error("invalid structured log envelope: {0}")]
    InvalidLogEvent(&'static str),

    #[error("unexpected empty eval stack")]
    UnexpectedEmptyStack,

    #[error("not enough items on stack: {0}")]
    NotEnoughItemsOnStack(usize),

    #[error("invalid object reference: {0}")]
    InvalidObjectRef(usize),

    #[error("type error: expected {expected}, got {got}")]
    TypeError { expected: Type, got: Type },

    #[error("rust type error during downcasting: expected typeid {expected:?}, got typeid {got:?}")]
    RustTypeError {
        expected: ::core::any::TypeId,
        got: ::core::any::TypeId,
    },

    #[error("a `{class}` instance holds a {got:?} payload, not a {expected:?} one")]
    RustPayloadMismatch {
        class: &'static str,
        expected: baml_base::RustPayloadKind,
        got: baml_base::RustPayloadKind,
    },

    #[error("cannot apply binary operation: {left} {op} {right}")]
    CannotApplyBinOp { left: Type, right: Type, op: BinOp },

    #[error("cannot apply comparison operation: {left} {op} {right}")]
    CannotApplyCmpOp { left: Type, right: Type, op: CmpOp },

    #[error("cannot apply unary operation: {op} {value}")]
    CannotApplyUnaryOp { op: UnaryOp, value: Type },

    #[error("jump offset overflowed instruction pointer")]
    InvalidJump,

    #[error("missing native function: {name}")]
    MissingNativeFunction { name: String },
    #[error("schema-aligned parsing produced a value its target cannot hold: {message}")]
    SapValue { message: String },

    #[error("unexpected constant kind: expected a TyTemplate constant at this index")]
    UnexpectedConstantKind,

    #[error("invalid compact opcode byte: {0}")]
    InvalidOpcode(u8),

    #[error("StoreGlobal executed outside of $init (globals are frozen post-init)")]
    StoreGlobalAfterInit,

    #[error("global slot {} was read before its initializer ran", slot.raw())]
    GlobalReadBeforeInit { slot: crate::GlobalIndex },

    #[error("bridge failure: {message}")]
    BridgeFailure { message: String },

    #[error(
        "operation `{operation}` threw a value outside its declared throws type `{declared}`: {detail}"
    )]
    UndeclaredThrow {
        operation: String,
        declared: String,
        detail: String,
    },

    #[error("malformed argument: {message}")]
    MalformedArgument { message: String },

    #[error("virtual call could not resolve interface method `{method}`")]
    UnresolvedVirtualCall { method: String },

    #[error("tuple of {arity} elements allocated at the type `{ty}`")]
    TupleTypeMismatch { arity: usize, ty: String },

    #[error(
        "impl rule's interface head is a {found} object, not an interface (resolving `{method}`)"
    )]
    ImplRuleHeadNotInterface { found: ObjectType, method: String },

    #[error("interface `{interface}` declares no method `{method}`")]
    UndeclaredInterfaceMethod { interface: String, method: String },

    #[error(
        "required method `{method}` of `{interface}` is neither provided by the impl nor defaulted"
    )]
    UnprovidedRequiredMethod { interface: String, method: String },

    #[error("interface default `{interface}.{method}` is declared but was never bound")]
    UnboundInterfaceDefault { interface: String, method: String },

    #[error("value collected as a provided `{interface}` override no longer resolves to one")]
    OverrideWalkSkew { interface: &'static str },

    #[error("virtual field access could not resolve field #{field_index} of `{interface}`")]
    UnresolvedVirtualFieldAccess {
        interface: String,
        field_index: usize,
    },

    #[error("could not realize type template: {message}")]
    TypeSubstitution { message: String },

    #[error("call arguments do not fit the callee: {0}")]
    CallLayout(baml_type::LayoutMismatch),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThrowKind {
    Fresh,
    Rethrow,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VmThrown {
    pub value: Value,
    pub throw_kind: ThrowKind,
    pub context: Option<Value>,
}

impl VmThrown {
    #[must_use]
    pub const fn fresh(value: Value) -> Self {
        Self {
            value,
            throw_kind: ThrowKind::Fresh,
            context: None,
        }
    }

    #[must_use]
    pub const fn rethrow(value: Value, context: Value) -> Self {
        Self {
            value,
            throw_kind: ThrowKind::Rethrow,
            context: Some(context),
        }
    }
}

#[derive(Debug, Error, PartialEq, Clone)]
pub enum VmError {
    #[error("uncaught throw: {0:?}")]
    Thrown(VmThrown),
    #[error("uncaught throw: {value:?}")]
    ThrownUnhandled {
        value: Value,
        trace: Vec<StackFrame>,
    },
    #[error("{0}")]
    InternalError(#[from] VmInternalError),
    #[error("{}", format_internal_error(source, trace))]
    TracedInternalError {
        source: VmInternalError,
        trace: Vec<StackFrame>,
    },
}

impl From<VmInternalError> for Box<VmError> {
    fn from(error: VmInternalError) -> Self {
        Box::new(VmError::from(error))
    }
}

impl VmError {
    #[must_use]
    pub const fn thrown_fresh(value: Value) -> Self {
        Self::Thrown(VmThrown::fresh(value))
    }
}

#[derive(Debug, Error, PartialEq, Clone)]
pub enum VmRustFnError {
    #[error("{0}")]
    Panic(#[from] VmPanic),
    #[error("{0}")]
    BamlError(#[from] VmBamlError),
    #[error("{0}")]
    InternalError(#[from] VmInternalError),
    #[error("thrown value")]
    Thrown { value: Value, throw_kind: ThrowKind },
}

impl VmRustFnError {
    #[must_use]
    pub const fn thrown_fresh(value: Value) -> Self {
        Self::Thrown {
            value,
            throw_kind: ThrowKind::Fresh,
        }
    }
}

pub const BUILTIN_SOURCE_PREFIX: &str = "<builtin>/";

#[derive(Debug, Clone, PartialEq)]
pub struct StackFrame {
    pub function_name: String,
    pub file_path: String,
    pub error_line: usize,
}

impl StackFrame {
    #[must_use]
    pub fn is_builtin(&self) -> bool {
        self.file_path.starts_with(BUILTIN_SOURCE_PREFIX)
    }
}

fn format_internal_error(err: &VmInternalError, trace: &[StackFrame]) -> String {
    use std::fmt::Write;
    let mut out = format_traceback(
        trace
            .iter()
            .map(|f| (f.file_path.as_str(), f.error_line, f.function_name.as_str())),
    );
    write!(out, "VM internal error: {err}").unwrap();
    out
}

pub fn format_traceback<'a>(frames: impl Iterator<Item = (&'a str, usize, &'a str)>) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    for (file, line, function_name) in frames {
        if out.is_empty() {
            writeln!(out, "Traceback (most recent call last):").unwrap();
        }
        writeln!(out, "  File \"{file}\", line {line}, in {function_name}").unwrap();
    }
    out
}
