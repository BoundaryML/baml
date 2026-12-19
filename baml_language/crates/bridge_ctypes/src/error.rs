use thiserror::Error;

#[derive(Debug, Error)]
pub enum CtypesError {
    #[error("Protobuf decode error: {}", bounded_decode_error(.0))]
    ProtobufDecode(#[from] prost::DecodeError),

    #[error("Null buffer pointer")]
    NullBuffer,

    #[error("Invalid handle key: {0}")]
    InvalidHandleKey(u64),

    #[error("Map entry missing key")]
    MapEntryMissingKey,

    #[error("map keys cross the boundary as strings; got an {0} key")]
    MapKeyNotString(&'static str),

    #[error("key `{0}` occurs more than once")]
    DuplicateKey(bex_project::Bounded),

    #[error("{field} is not supported and must be empty")]
    UnsupportedTypeField { field: &'static str },

    #[error("handle key {0} occurs as more than one kind of handle")]
    HandleKindConflict(u64),

    #[error("Invalid bigint hex string ({len} bytes)")]
    InvalidBigint { len: usize },

    #[error("Invalid decimal bigint literal ({len} bytes)")]
    InvalidBigintLiteral { len: usize },

    #[error("InboundValue.{node} must state its type in value_type ({expected})")]
    MissingValueType {
        node: &'static str,
        expected: &'static str,
    },

    #[error("InboundValue.{node} implies its own type; value_type must be absent")]
    UnexpectedValueType { node: &'static str },

    #[error("InboundValue.{node} states `{stated}`, which is not {expected}")]
    ValueTypeShape {
        node: &'static str,
        expected: &'static str,
        stated: bex_project::Bounded,
    },

    #[error("a wire type may not contain a {variant}; every type on the wire is realized")]
    UnrealizedType { variant: &'static str },

    #[error("wire type is missing its {position}")]
    IncompleteType { position: &'static str },

    #[error(
        "wire type names `{label}` by label only; a runtime declaration is referenced by its handle"
    )]
    AnonymousHeadStated { label: bex_project::Bounded },

    #[error("Invalid float literal in a wire type ({len} bytes)")]
    InvalidFloatLiteral { len: usize },

    #[error("wire type references handle key {0}, which is not a declaration")]
    LiveHeadNotADeclaration(u64),

    #[error("class_value states a runtime class; an instance of one is passed as it was received")]
    ClassValueOfRuntimeClass,

    #[error("Union selected type `{selected}` is not a member of declared union `{union}`")]
    UnionSelectedTypeNotMember { selected: String, union: String },

    #[error("InboundValue.js_number_value is no longer accepted: send int_value or float_value")]
    JsNumberValueRetired,

    #[error("BamlValueMedia.media is {0}, which is not IMAGE, AUDIO, PDF or VIDEO")]
    MediaKindInvalid(i32),

    #[error("Internal error: {0}")]
    InternalError(String),
}

fn bounded_decode_error(error: &prost::DecodeError) -> String {
    let rendered = error.to_string();
    let rendered = rendered
        .strip_prefix("failed to decode Protobuf message: ")
        .unwrap_or(&rendered);
    match rendered.rsplit_once(": ") {
        Some((path, reason)) => format!("{reason} (at `{}`)", bex_project::Bounded::text(path)),
        None => rendered.to_string(),
    }
}
