#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct BamlHandle {
    #[prost(uint64, tag = "1")]
    pub key: u64,
    #[prost(enumeration = "BamlHandleType", tag = "2")]
    pub handle_type: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum BamlHandleType {
    HandleUnspecified = 0,
    UntaggedBexHeap = 2,
    FunctionRef = 5,
    AdtMediaImage = 6,
    AdtMediaAudio = 7,
    AdtMediaVideo = 8,
    AdtMediaPdf = 9,
    AdtPromptAst = 11,
    AdtTaggedHeapHandle = 14,
    HostValueCallable = 15,
    HostValueOpaque = 16,
    AdtFunctionSpec = 17,
    AdtRuntimeValue = 18,
    InvocationState = 19,
    TraceReservation = 20,
    HostValuePin = 21,
}
impl BamlHandleType {
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::HandleUnspecified => "HANDLE_UNSPECIFIED",
            Self::UntaggedBexHeap => "UNTAGGED_BEX_HEAP",
            Self::FunctionRef => "FUNCTION_REF",
            Self::AdtMediaImage => "ADT_MEDIA_IMAGE",
            Self::AdtMediaAudio => "ADT_MEDIA_AUDIO",
            Self::AdtMediaVideo => "ADT_MEDIA_VIDEO",
            Self::AdtMediaPdf => "ADT_MEDIA_PDF",
            Self::AdtPromptAst => "ADT_PROMPT_AST",
            Self::AdtTaggedHeapHandle => "ADT_TAGGED_HEAP_HANDLE",
            Self::HostValueCallable => "HOST_VALUE_CALLABLE",
            Self::HostValueOpaque => "HOST_VALUE_OPAQUE",
            Self::AdtFunctionSpec => "ADT_FUNCTION_SPEC",
            Self::AdtRuntimeValue => "ADT_RUNTIME_VALUE",
            Self::InvocationState => "INVOCATION_STATE",
            Self::TraceReservation => "TRACE_RESERVATION",
            Self::HostValuePin => "HOST_VALUE_PIN",
        }
    }
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "HANDLE_UNSPECIFIED" => Some(Self::HandleUnspecified),
            "UNTAGGED_BEX_HEAP" => Some(Self::UntaggedBexHeap),
            "FUNCTION_REF" => Some(Self::FunctionRef),
            "ADT_MEDIA_IMAGE" => Some(Self::AdtMediaImage),
            "ADT_MEDIA_AUDIO" => Some(Self::AdtMediaAudio),
            "ADT_MEDIA_VIDEO" => Some(Self::AdtMediaVideo),
            "ADT_MEDIA_PDF" => Some(Self::AdtMediaPdf),
            "ADT_PROMPT_AST" => Some(Self::AdtPromptAst),
            "ADT_TAGGED_HEAP_HANDLE" => Some(Self::AdtTaggedHeapHandle),
            "HOST_VALUE_CALLABLE" => Some(Self::HostValueCallable),
            "HOST_VALUE_OPAQUE" => Some(Self::HostValueOpaque),
            "ADT_FUNCTION_SPEC" => Some(Self::AdtFunctionSpec),
            "ADT_RUNTIME_VALUE" => Some(Self::AdtRuntimeValue),
            "INVOCATION_STATE" => Some(Self::InvocationState),
            "TRACE_RESERVATION" => Some(Self::TraceReservation),
            "HOST_VALUE_PIN" => Some(Self::HostValuePin),
            _ => None,
        }
    }
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct BamlTy {
    #[prost(oneof = "baml_ty::Ty", tags = "1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 17, 18, 19, 22, 23, 24, 25")]
    pub ty: ::core::option::Option<baml_ty::Ty>,
}
pub mod baml_ty {
    #[derive(Clone, PartialEq, ::prost::Oneof)]
    pub enum Ty {
        #[prost(message, tag = "1")]
        Primitive(super::BamlTyPrimitive),
        #[prost(message, tag = "2")]
        ClassTy(super::BamlTyClass),
        #[prost(message, tag = "3")]
        Enum(super::BamlTyEnum),
        #[prost(message, tag = "4")]
        List(::prost::alloc::boxed::Box<super::BamlTyList>),
        #[prost(message, tag = "5")]
        Map(::prost::alloc::boxed::Box<super::BamlTyMap>),
        #[prost(message, tag = "6")]
        Optional(::prost::alloc::boxed::Box<super::BamlTyOptional>),
        #[prost(message, tag = "7")]
        Union(super::BamlTyUnion),
        #[prost(message, tag = "8")]
        Literal(super::BamlTyLiteral),
        #[prost(message, tag = "9")]
        TypeAlias(super::BamlTyTypeAlias),
        #[prost(message, tag = "10")]
        Unknown(super::BamlTyUnknown),
        #[prost(message, tag = "11")]
        Media(super::BamlTyMedia),
        #[prost(message, tag = "12")]
        Interface(super::BamlTyInterface),
        #[prost(message, tag = "13")]
        EnumVariant(super::BamlTyEnumVariant),
        #[prost(message, tag = "14")]
        Function(::prost::alloc::boxed::Box<super::BamlTyFunction>),
        #[prost(message, tag = "15")]
        Future(::prost::alloc::boxed::Box<super::BamlTyFuture>),
        #[prost(message, tag = "17")]
        MetaType(super::BamlTyMetaType),
        #[prost(message, tag = "18")]
        Resource(super::BamlTyResource),
        #[prost(message, tag = "19")]
        PromptAst(super::BamlTyPromptAst),
        #[prost(message, tag = "22")]
        TypeVar(super::BamlTyTypeVar),
        #[prost(message, tag = "23")]
        AssociatedTypeProjection(::prost::alloc::boxed::Box<super::BamlTyAssociatedTypeProjection>),
        #[prost(message, tag = "24")]
        Never(super::BamlTyNever),
        #[prost(message, tag = "25")]
        Tuple(super::BamlTyTuple),
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct BamlTyPrimitive {
    #[prost(enumeration = "BamlTyPrimitiveKind", tag = "1")]
    pub kind: i32,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct BamlTyClass {
    #[prost(message, repeated, tag = "2")]
    pub type_args: ::prost::alloc::vec::Vec<BamlTy>,
    #[prost(oneof = "baml_ty_class::Head", tags = "1, 3, 4")]
    pub head: ::core::option::Option<baml_ty_class::Head>,
}
pub mod baml_ty_class {
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Oneof)]
    pub enum Head {
        #[prost(string, tag = "1")]
        Name(::prost::alloc::string::String),
        #[prost(uint64, tag = "3")]
        Live(u64),
        #[prost(string, tag = "4")]
        AnonymousLabel(::prost::alloc::string::String),
    }
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct BamlTyTypeAlias {
    #[prost(message, repeated, tag = "2")]
    pub type_args: ::prost::alloc::vec::Vec<BamlTy>,
    #[prost(oneof = "baml_ty_type_alias::Head", tags = "1, 3, 4")]
    pub head: ::core::option::Option<baml_ty_type_alias::Head>,
}
pub mod baml_ty_type_alias {
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Oneof)]
    pub enum Head {
        #[prost(string, tag = "1")]
        Name(::prost::alloc::string::String),
        #[prost(uint64, tag = "3")]
        Live(u64),
        #[prost(string, tag = "4")]
        AnonymousLabel(::prost::alloc::string::String),
    }
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct BamlTyEnum {
    #[prost(oneof = "baml_ty_enum::Head", tags = "1, 2, 3")]
    pub head: ::core::option::Option<baml_ty_enum::Head>,
}
pub mod baml_ty_enum {
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Oneof)]
    pub enum Head {
        #[prost(string, tag = "1")]
        Name(::prost::alloc::string::String),
        #[prost(uint64, tag = "2")]
        Live(u64),
        #[prost(string, tag = "3")]
        AnonymousLabel(::prost::alloc::string::String),
    }
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct BamlTyList {
    #[prost(message, optional, boxed, tag = "1")]
    pub item: ::core::option::Option<::prost::alloc::boxed::Box<BamlTy>>,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct BamlTyMap {
    #[prost(message, optional, boxed, tag = "1")]
    pub key: ::core::option::Option<::prost::alloc::boxed::Box<BamlTy>>,
    #[prost(message, optional, boxed, tag = "2")]
    pub value: ::core::option::Option<::prost::alloc::boxed::Box<BamlTy>>,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct BamlTyOptional {
    #[prost(message, optional, boxed, tag = "1")]
    pub inner: ::core::option::Option<::prost::alloc::boxed::Box<BamlTy>>,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct BamlTyUnion {
    #[prost(message, repeated, tag = "1")]
    pub options: ::prost::alloc::vec::Vec<BamlTy>,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct BamlTyTuple {
    #[prost(message, repeated, tag = "1")]
    pub items: ::prost::alloc::vec::Vec<BamlTy>,
}
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct BamlTyUnknown {
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct BamlTyLiteral {
    #[prost(oneof = "baml_ty_literal::Literal", tags = "1, 2, 3, 4, 5")]
    pub literal: ::core::option::Option<baml_ty_literal::Literal>,
}
pub mod baml_ty_literal {
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Oneof)]
    pub enum Literal {
        #[prost(string, tag = "1")]
        StringValue(::prost::alloc::string::String),
        #[prost(int64, tag = "2")]
        IntValue(i64),
        #[prost(bool, tag = "3")]
        BoolValue(bool),
        #[prost(string, tag = "4")]
        BigintValue(::prost::alloc::string::String),
        #[prost(string, tag = "5")]
        FloatValue(::prost::alloc::string::String),
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct BamlTyMedia {
    #[prost(enumeration = "BamlTyMediaKind", tag = "1")]
    pub kind: i32,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct BamlTyInterface {
    #[prost(message, repeated, tag = "2")]
    pub type_args: ::prost::alloc::vec::Vec<BamlTy>,
    #[prost(message, repeated, tag = "3")]
    pub bindings: ::prost::alloc::vec::Vec<BamlTyAssociatedBinding>,
    #[prost(oneof = "baml_ty_interface::Head", tags = "1, 4, 5")]
    pub head: ::core::option::Option<baml_ty_interface::Head>,
}
pub mod baml_ty_interface {
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Oneof)]
    pub enum Head {
        #[prost(string, tag = "1")]
        Name(::prost::alloc::string::String),
        #[prost(uint64, tag = "4")]
        Live(u64),
        #[prost(string, tag = "5")]
        AnonymousLabel(::prost::alloc::string::String),
    }
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct BamlTyAssociatedBinding {
    #[prost(string, tag = "1")]
    pub name: ::prost::alloc::string::String,
    #[prost(message, optional, tag = "2")]
    pub ty: ::core::option::Option<BamlTy>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct BamlTyEnumVariant {
    #[prost(string, tag = "2")]
    pub variant: ::prost::alloc::string::String,
    #[prost(oneof = "baml_ty_enum_variant::Head", tags = "1, 3, 4")]
    pub head: ::core::option::Option<baml_ty_enum_variant::Head>,
}
pub mod baml_ty_enum_variant {
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Oneof)]
    pub enum Head {
        #[prost(string, tag = "1")]
        Name(::prost::alloc::string::String),
        #[prost(uint64, tag = "3")]
        Live(u64),
        #[prost(string, tag = "4")]
        AnonymousLabel(::prost::alloc::string::String),
    }
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct BamlTyFunctionParam {
    #[prost(string, optional, tag = "1")]
    pub name: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(message, optional, tag = "2")]
    pub ty: ::core::option::Option<BamlTy>,
    #[prost(enumeration = "BamlTyFunctionParamMode", tag = "3")]
    pub mode: i32,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct BamlTyFunction {
    #[prost(string, repeated, tag = "1")]
    pub generic_params: ::prost::alloc::vec::Vec<::prost::alloc::string::String>,
    #[prost(message, repeated, tag = "3")]
    pub params: ::prost::alloc::vec::Vec<BamlTyFunctionParam>,
    #[prost(message, optional, boxed, tag = "4")]
    pub ret: ::core::option::Option<::prost::alloc::boxed::Box<BamlTy>>,
    #[prost(message, optional, boxed, tag = "5")]
    pub throws: ::core::option::Option<::prost::alloc::boxed::Box<BamlTy>>,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct BamlTyFuture {
    #[prost(message, optional, boxed, tag = "1")]
    pub value: ::core::option::Option<::prost::alloc::boxed::Box<BamlTy>>,
    #[prost(message, optional, boxed, tag = "2")]
    pub error: ::core::option::Option<::prost::alloc::boxed::Box<BamlTy>>,
}
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct BamlTyMetaType {
}
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct BamlTyResource {
}
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct BamlTyPromptAst {
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct BamlTyTypeVar {
    #[prost(string, tag = "1")]
    pub name: ::prost::alloc::string::String,
    #[prost(uint32, tag = "2")]
    pub index: u32,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct BamlTyAssociatedTypeProjection {
    #[prost(message, optional, boxed, tag = "1")]
    pub base: ::core::option::Option<::prost::alloc::boxed::Box<BamlTy>>,
    #[prost(message, optional, boxed, tag = "2")]
    pub interface: ::core::option::Option<::prost::alloc::boxed::Box<BamlTy>>,
    #[prost(string, tag = "3")]
    pub member: ::prost::alloc::string::String,
}
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct BamlTyNever {
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum BamlTyPrimitiveKind {
    BamlTyPrimitiveUnspecified = 0,
    BamlTyPrimitiveString = 1,
    BamlTyPrimitiveInt = 2,
    BamlTyPrimitiveFloat = 3,
    BamlTyPrimitiveBool = 4,
    BamlTyPrimitiveNull = 5,
    BamlTyPrimitiveBytes = 6,
    BamlTyPrimitiveBigint = 7,
}
impl BamlTyPrimitiveKind {
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::BamlTyPrimitiveUnspecified => "BAML_TY_PRIMITIVE_UNSPECIFIED",
            Self::BamlTyPrimitiveString => "BAML_TY_PRIMITIVE_STRING",
            Self::BamlTyPrimitiveInt => "BAML_TY_PRIMITIVE_INT",
            Self::BamlTyPrimitiveFloat => "BAML_TY_PRIMITIVE_FLOAT",
            Self::BamlTyPrimitiveBool => "BAML_TY_PRIMITIVE_BOOL",
            Self::BamlTyPrimitiveNull => "BAML_TY_PRIMITIVE_NULL",
            Self::BamlTyPrimitiveBytes => "BAML_TY_PRIMITIVE_BYTES",
            Self::BamlTyPrimitiveBigint => "BAML_TY_PRIMITIVE_BIGINT",
        }
    }
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "BAML_TY_PRIMITIVE_UNSPECIFIED" => Some(Self::BamlTyPrimitiveUnspecified),
            "BAML_TY_PRIMITIVE_STRING" => Some(Self::BamlTyPrimitiveString),
            "BAML_TY_PRIMITIVE_INT" => Some(Self::BamlTyPrimitiveInt),
            "BAML_TY_PRIMITIVE_FLOAT" => Some(Self::BamlTyPrimitiveFloat),
            "BAML_TY_PRIMITIVE_BOOL" => Some(Self::BamlTyPrimitiveBool),
            "BAML_TY_PRIMITIVE_NULL" => Some(Self::BamlTyPrimitiveNull),
            "BAML_TY_PRIMITIVE_BYTES" => Some(Self::BamlTyPrimitiveBytes),
            "BAML_TY_PRIMITIVE_BIGINT" => Some(Self::BamlTyPrimitiveBigint),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum BamlTyMediaKind {
    Unspecified = 0,
    Image = 1,
    Audio = 2,
    Video = 3,
    Pdf = 4,
    Generic = 5,
}
impl BamlTyMediaKind {
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "BAML_TY_MEDIA_KIND_UNSPECIFIED",
            Self::Image => "BAML_TY_MEDIA_KIND_IMAGE",
            Self::Audio => "BAML_TY_MEDIA_KIND_AUDIO",
            Self::Video => "BAML_TY_MEDIA_KIND_VIDEO",
            Self::Pdf => "BAML_TY_MEDIA_KIND_PDF",
            Self::Generic => "BAML_TY_MEDIA_KIND_GENERIC",
        }
    }
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "BAML_TY_MEDIA_KIND_UNSPECIFIED" => Some(Self::Unspecified),
            "BAML_TY_MEDIA_KIND_IMAGE" => Some(Self::Image),
            "BAML_TY_MEDIA_KIND_AUDIO" => Some(Self::Audio),
            "BAML_TY_MEDIA_KIND_VIDEO" => Some(Self::Video),
            "BAML_TY_MEDIA_KIND_PDF" => Some(Self::Pdf),
            "BAML_TY_MEDIA_KIND_GENERIC" => Some(Self::Generic),
            _ => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum BamlTyFunctionParamMode {
    Unspecified = 0,
    Required = 1,
    Optional = 2,
}
impl BamlTyFunctionParamMode {
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "BAML_TY_FUNCTION_PARAM_MODE_UNSPECIFIED",
            Self::Required => "BAML_TY_FUNCTION_PARAM_MODE_REQUIRED",
            Self::Optional => "BAML_TY_FUNCTION_PARAM_MODE_OPTIONAL",
        }
    }
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "BAML_TY_FUNCTION_PARAM_MODE_UNSPECIFIED" => Some(Self::Unspecified),
            "BAML_TY_FUNCTION_PARAM_MODE_REQUIRED" => Some(Self::Required),
            "BAML_TY_FUNCTION_PARAM_MODE_OPTIONAL" => Some(Self::Optional),
            _ => None,
        }
    }
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct BamlOutboundResult {
    #[prost(oneof = "baml_outbound_result::Result", tags = "1, 2, 3")]
    pub result: ::core::option::Option<baml_outbound_result::Result>,
}
pub mod baml_outbound_result {
    #[derive(Clone, PartialEq, ::prost::Oneof)]
    pub enum Result {
        #[prost(message, tag = "1")]
        Ok(super::BamlOutboundValue),
        #[prost(message, tag = "2")]
        Error(super::BamlOutboundError),
        #[prost(message, tag = "3")]
        Panic(super::BamlOutboundPanic),
    }
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct BamlOutboundError {
    #[prost(message, optional, tag = "1")]
    pub value: ::core::option::Option<BamlOutboundValue>,
    #[prost(string, repeated, tag = "2")]
    pub trace: ::prost::alloc::vec::Vec<::prost::alloc::string::String>,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct BamlOutboundPanic {
    #[prost(message, optional, tag = "1")]
    pub value: ::core::option::Option<BamlOutboundValue>,
    #[prost(string, repeated, tag = "2")]
    pub trace: ::prost::alloc::vec::Vec<::prost::alloc::string::String>,
    #[prost(bool, tag = "3")]
    pub is_exit_panic: bool,
    #[prost(int64, tag = "4")]
    pub exit_code: i64,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct BamlOutboundValue {
    #[prost(oneof = "baml_outbound_value::Value", tags = "2, 3, 4, 5, 6, 7, 8, 9, 11, 12, 13, 16, 17, 18, 19, 20, 21, 23")]
    pub value: ::core::option::Option<baml_outbound_value::Value>,
}
pub mod baml_outbound_value {
    #[derive(Clone, PartialEq, ::prost::Oneof)]
    pub enum Value {
        #[prost(message, tag = "2")]
        NullValue(super::BamlValueNull),
        #[prost(string, tag = "3")]
        StringValue(::prost::alloc::string::String),
        #[prost(int64, tag = "4")]
        IntValue(i64),
        #[prost(double, tag = "5")]
        FloatValue(f64),
        #[prost(bool, tag = "6")]
        BoolValue(bool),
        #[prost(message, tag = "7")]
        ClassValue(super::BamlValueClass),
        #[prost(message, tag = "8")]
        EnumValue(super::BamlValueEnum),
        #[prost(message, tag = "9")]
        LiteralValue(super::BamlLiteralValue),
        #[prost(message, tag = "11")]
        ListValue(super::BamlValueList),
        #[prost(message, tag = "12")]
        MapValue(super::BamlValueMap),
        #[prost(message, tag = "13")]
        UnionVariantValue(::prost::alloc::boxed::Box<super::BamlValueUnionVariant>),
        #[prost(message, tag = "16")]
        HandleValue(super::BamlOutboundHandle),
        #[prost(message, tag = "17")]
        MediaValue(super::BamlValueMedia),
        #[prost(message, tag = "18")]
        PromptAstValue(super::BamlValuePromptAst),
        #[prost(bytes, tag = "19")]
        Uint8arrayValue(::prost::alloc::vec::Vec<u8>),
        #[prost(string, tag = "20")]
        BigintValue(::prost::alloc::string::String),
        #[prost(message, tag = "21")]
        TyValue(super::BamlTy),
        #[prost(message, tag = "23")]
        TupleValue(super::BamlValueTuple),
    }
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct BamlOutboundHandle {
    #[prost(uint64, tag = "1")]
    pub key: u64,
    #[prost(enumeration = "BamlHandleType", tag = "2")]
    pub handle_type: i32,
    #[prost(message, optional, tag = "3")]
    pub ty: ::core::option::Option<BamlTy>,
    #[prost(uint64, tag = "4")]
    pub pin: u64,
}
#[derive(Clone, Copy, PartialEq, Eq, Hash, ::prost::Message)]
pub struct BamlValueNull {
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct BamlValueList {
    #[prost(message, optional, tag = "1")]
    pub item_type: ::core::option::Option<BamlTy>,
    #[prost(message, repeated, tag = "2")]
    pub items: ::prost::alloc::vec::Vec<BamlOutboundValue>,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct BamlValueTuple {
    #[prost(message, repeated, tag = "1")]
    pub items: ::prost::alloc::vec::Vec<BamlOutboundValue>,
    #[prost(message, optional, tag = "2")]
    pub tuple_type: ::core::option::Option<BamlTy>,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct BamlOutboundMapEntry {
    #[prost(string, tag = "1")]
    pub key: ::prost::alloc::string::String,
    #[prost(message, optional, tag = "2")]
    pub value: ::core::option::Option<BamlOutboundValue>,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct BamlValueMap {
    #[prost(message, optional, tag = "1")]
    pub key_type: ::core::option::Option<BamlTy>,
    #[prost(message, optional, tag = "2")]
    pub value_type: ::core::option::Option<BamlTy>,
    #[prost(message, repeated, tag = "3")]
    pub entries: ::prost::alloc::vec::Vec<BamlOutboundMapEntry>,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct BamlValueClass {
    #[prost(string, tag = "1")]
    pub name: ::prost::alloc::string::String,
    #[prost(message, repeated, tag = "2")]
    pub fields: ::prost::alloc::vec::Vec<BamlOutboundMapEntry>,
    #[prost(message, repeated, tag = "3")]
    pub type_args: ::prost::alloc::vec::Vec<BamlTy>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct BamlValueEnum {
    #[prost(string, tag = "1")]
    pub name: ::prost::alloc::string::String,
    #[prost(string, tag = "2")]
    pub value: ::prost::alloc::string::String,
    #[prost(bool, tag = "3")]
    pub is_dynamic: bool,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct BamlValueUnionVariant {
    #[prost(string, tag = "1")]
    pub name: ::prost::alloc::string::String,
    #[prost(bool, tag = "2")]
    pub is_optional: bool,
    #[prost(bool, tag = "3")]
    pub is_single_pattern: bool,
    #[prost(message, optional, tag = "4")]
    pub self_type: ::core::option::Option<BamlTy>,
    #[prost(string, tag = "5")]
    pub value_option_name: ::prost::alloc::string::String,
    #[prost(message, optional, boxed, tag = "6")]
    pub value: ::core::option::Option<::prost::alloc::boxed::Box<BamlOutboundValue>>,
    #[prost(uint32, optional, tag = "8")]
    pub selected_option_index: ::core::option::Option<u32>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct BamlValueMedia {
    #[prost(enumeration = "MediaTypeEnum", tag = "1")]
    pub media: i32,
    #[prost(string, optional, tag = "2")]
    pub mime_type: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(oneof = "baml_value_media::Value", tags = "3, 4, 6")]
    pub value: ::core::option::Option<baml_value_media::Value>,
}
pub mod baml_value_media {
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Oneof)]
    pub enum Value {
        #[prost(string, tag = "3")]
        Url(::prost::alloc::string::String),
        #[prost(string, tag = "4")]
        Base64(::prost::alloc::string::String),
        #[prost(message, tag = "6")]
        FileContent(super::BamlValueMediaFileContent),
    }
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct BamlValueMediaFileContent {
    #[prost(string, tag = "1")]
    pub name: ::prost::alloc::string::String,
    #[prost(string, tag = "2")]
    pub base64: ::prost::alloc::string::String,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct BamlValuePromptAst {
    #[prost(oneof = "baml_value_prompt_ast::Value", tags = "1, 2, 3")]
    pub value: ::core::option::Option<baml_value_prompt_ast::Value>,
}
pub mod baml_value_prompt_ast {
    #[derive(Clone, PartialEq, ::prost::Oneof)]
    pub enum Value {
        #[prost(message, tag = "1")]
        Simple(super::BamlValuePromptAstSimple),
        #[prost(message, tag = "2")]
        Message(super::BamlValuePromptAstMessage),
        #[prost(message, tag = "3")]
        Multiple(super::BamlValuePromptAstMultiple),
    }
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct BamlValuePromptAstMessage {
    #[prost(string, tag = "1")]
    pub role: ::prost::alloc::string::String,
    #[prost(message, optional, tag = "2")]
    pub content: ::core::option::Option<BamlValuePromptAstSimple>,
    #[prost(string, tag = "3")]
    pub metadata_as_json: ::prost::alloc::string::String,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct BamlValuePromptAstMultiple {
    #[prost(message, repeated, tag = "1")]
    pub items: ::prost::alloc::vec::Vec<BamlValuePromptAst>,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct BamlValuePromptAstSimple {
    #[prost(oneof = "baml_value_prompt_ast_simple::Value", tags = "1, 2, 3")]
    pub value: ::core::option::Option<baml_value_prompt_ast_simple::Value>,
}
pub mod baml_value_prompt_ast_simple {
    #[derive(Clone, PartialEq, ::prost::Oneof)]
    pub enum Value {
        #[prost(string, tag = "1")]
        String(::prost::alloc::string::String),
        #[prost(message, tag = "2")]
        Media(super::BamlValueMedia),
        #[prost(message, tag = "3")]
        Multiple(super::BamlValuePromptAstSimpleMultiple),
    }
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct BamlValuePromptAstSimpleMultiple {
    #[prost(message, repeated, tag = "1")]
    pub items: ::prost::alloc::vec::Vec<BamlValuePromptAstSimple>,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct BamlToHostCall {
    #[prost(message, repeated, tag = "1")]
    pub args: ::prost::alloc::vec::Vec<BamlToHostArg>,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct HostInvocation {
    #[prost(uint64, tag = "1")]
    pub host_value_key: u64,
    #[prost(uint32, tag = "2")]
    pub callback_id: u32,
    #[prost(bytes = "vec", tag = "3")]
    pub application_args: ::prost::alloc::vec::Vec<u8>,
    #[prost(uint64, tag = "4")]
    pub effective_state: u64,
    #[prost(uint64, tag = "5")]
    pub host_environment: u64,
    #[prost(message, optional, tag = "6")]
    pub cancel: ::core::option::Option<BamlOutboundValue>,
    #[prost(uint64, optional, tag = "7")]
    pub deadline_ns: ::core::option::Option<u64>,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct BamlToHostArg {
    #[prost(message, optional, tag = "1")]
    pub value: ::core::option::Option<BamlOutboundValue>,
    #[prost(string, tag = "2")]
    pub arg_name: ::prost::alloc::string::String,
    #[prost(bool, tag = "3")]
    pub is_optional_arg: bool,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct BamlLiteralValue {
    #[prost(oneof = "baml_literal_value::Literal", tags = "1, 2, 3, 4, 5")]
    pub literal: ::core::option::Option<baml_literal_value::Literal>,
}
pub mod baml_literal_value {
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Oneof)]
    pub enum Literal {
        #[prost(string, tag = "1")]
        StringValue(::prost::alloc::string::String),
        #[prost(int64, tag = "2")]
        IntValue(i64),
        #[prost(bool, tag = "3")]
        BoolValue(bool),
        #[prost(string, tag = "4")]
        BigintValue(::prost::alloc::string::String),
        #[prost(string, tag = "5")]
        FloatValue(::prost::alloc::string::String),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum MediaTypeEnum {
    MediaTypeUnspecified = 0,
    Image = 1,
    Audio = 2,
    Pdf = 3,
    Video = 4,
}
impl MediaTypeEnum {
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::MediaTypeUnspecified => "MEDIA_TYPE_UNSPECIFIED",
            Self::Image => "IMAGE",
            Self::Audio => "AUDIO",
            Self::Pdf => "PDF",
            Self::Video => "VIDEO",
        }
    }
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "MEDIA_TYPE_UNSPECIFIED" => Some(Self::MediaTypeUnspecified),
            "IMAGE" => Some(Self::Image),
            "AUDIO" => Some(Self::Audio),
            "PDF" => Some(Self::Pdf),
            "VIDEO" => Some(Self::Video),
            _ => None,
        }
    }
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct InboundValue {
    #[prost(message, optional, tag = "1")]
    pub value_type: ::core::option::Option<BamlTy>,
    #[prost(oneof = "inbound_value::Value", tags = "2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 15, 16, 17")]
    pub value: ::core::option::Option<inbound_value::Value>,
}
pub mod inbound_value {
    #[derive(Clone, PartialEq, ::prost::Oneof)]
    pub enum Value {
        #[prost(string, tag = "2")]
        StringValue(::prost::alloc::string::String),
        #[prost(int64, tag = "3")]
        IntValue(i64),
        #[prost(double, tag = "4")]
        FloatValue(f64),
        #[prost(bool, tag = "5")]
        BoolValue(bool),
        #[prost(message, tag = "6")]
        ListValue(super::InboundListValue),
        #[prost(message, tag = "7")]
        MapValue(super::InboundMapValue),
        #[prost(message, tag = "8")]
        ClassValue(super::InboundClassValue),
        #[prost(message, tag = "9")]
        EnumValue(super::InboundEnumValue),
        #[prost(message, tag = "10")]
        Handle(super::BamlHandle),
        #[prost(bytes, tag = "11")]
        Uint8arrayValue(::prost::alloc::vec::Vec<u8>),
        #[prost(string, tag = "12")]
        BigintValue(::prost::alloc::string::String),
        #[prost(message, tag = "13")]
        TyValue(super::BamlTy),
        #[prost(message, tag = "15")]
        MediaValue(super::BamlValueMedia),
        #[prost(message, tag = "16")]
        PromptAstValue(super::BamlValuePromptAst),
        #[prost(double, tag = "17")]
        JsNumberValue(f64),
    }
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct InboundListValue {
    #[prost(message, repeated, tag = "1")]
    pub values: ::prost::alloc::vec::Vec<InboundValue>,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct InboundMapValue {
    #[prost(message, repeated, tag = "1")]
    pub entries: ::prost::alloc::vec::Vec<InboundMapEntry>,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct InboundMapEntry {
    #[prost(message, optional, tag = "6")]
    pub value: ::core::option::Option<InboundValue>,
    #[prost(oneof = "inbound_map_entry::Key", tags = "1, 2, 3, 5")]
    pub key: ::core::option::Option<inbound_map_entry::Key>,
}
pub mod inbound_map_entry {
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Oneof)]
    pub enum Key {
        #[prost(string, tag = "1")]
        StringKey(::prost::alloc::string::String),
        #[prost(int64, tag = "2")]
        IntKey(i64),
        #[prost(bool, tag = "3")]
        BoolKey(bool),
        #[prost(message, tag = "5")]
        EnumKey(super::InboundEnumValue),
    }
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct InboundClassValue {
    #[prost(message, repeated, tag = "2")]
    pub fields: ::prost::alloc::vec::Vec<InboundMapEntry>,
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct InboundEnumValue {
    #[prost(string, tag = "1")]
    pub name: ::prost::alloc::string::String,
    #[prost(string, tag = "2")]
    pub value: ::prost::alloc::string::String,
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct BamlTyArg {
    #[prost(string, tag = "1")]
    pub type_var: ::prost::alloc::string::String,
    #[prost(message, optional, tag = "2")]
    pub type_value: ::core::option::Option<BamlTy>,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct CallFunctionArgs {
    #[prost(message, repeated, tag = "1")]
    pub kwargs: ::prost::alloc::vec::Vec<InboundMapEntry>,
    #[prost(uint64, tag = "2")]
    pub call_id: u64,
    #[prost(message, repeated, tag = "3")]
    pub type_args: ::prost::alloc::vec::Vec<BamlTyArg>,
    #[prost(message, optional, tag = "6")]
    pub invocation: ::core::option::Option<InvocationOptions>,
    #[prost(oneof = "call_function_args::CallTarget", tags = "4, 5")]
    pub call_target: ::core::option::Option<call_function_args::CallTarget>,
}
pub mod call_function_args {
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Oneof)]
    pub enum CallTarget {
        #[prost(string, tag = "4")]
        FunctionName(::prost::alloc::string::String),
        #[prost(uint64, tag = "5")]
        FunctionHandle(u64),
    }
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct InvocationOptions {
    #[prost(message, optional, tag = "1")]
    pub trace: ::core::option::Option<TraceSelection>,
    #[prost(message, optional, tag = "2")]
    pub cancel: ::core::option::Option<InboundValue>,
    #[prost(uint64, optional, tag = "3")]
    pub deadline_ns: ::core::option::Option<u64>,
    #[prost(uint64, tag = "4")]
    pub inherited_state: u64,
    #[prost(uint64, tag = "5")]
    pub host_environment: u64,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct TraceSelection {
    #[prost(oneof = "trace_selection::Selection", tags = "1, 2")]
    pub selection: ::core::option::Option<trace_selection::Selection>,
}
pub mod trace_selection {
    #[derive(Clone, PartialEq, ::prost::Oneof)]
    pub enum Selection {
        #[prost(message, tag = "1")]
        Options(super::TraceOptions),
        #[prost(uint64, tag = "2")]
        Reservation(u64),
    }
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct TraceOptions {
    #[prost(enumeration = "TraceMode", optional, tag = "1")]
    pub mode: ::core::option::Option<i32>,
    #[prost(bool, optional, tag = "2")]
    pub inputs: ::core::option::Option<bool>,
    #[prost(bool, optional, tag = "3")]
    pub output: ::core::option::Option<bool>,
    #[prost(bool, optional, tag = "4")]
    pub error: ::core::option::Option<bool>,
    #[prost(string, optional, tag = "5")]
    pub distinct_id: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(map = "string, message", tag = "6")]
    pub metadata: ::std::collections::HashMap<::prost::alloc::string::String, TraceMetadataValue>,
}
#[derive(Clone, PartialEq, ::prost::Message)]
pub struct TraceMetadataValue {
    #[prost(oneof = "trace_metadata_value::Value", tags = "1, 2, 3, 4, 5")]
    pub value: ::core::option::Option<trace_metadata_value::Value>,
}
pub mod trace_metadata_value {
    #[derive(Clone, PartialEq, ::prost::Oneof)]
    pub enum Value {
        #[prost(string, tag = "1")]
        StringValue(::prost::alloc::string::String),
        #[prost(sint64, tag = "2")]
        IntValue(i64),
        #[prost(double, tag = "3")]
        FloatValue(f64),
        #[prost(bool, tag = "4")]
        BoolValue(bool),
        #[prost(bool, tag = "5")]
        Remove(bool),
    }
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct CallAck {
    #[prost(oneof = "call_ack::Response", tags = "1")]
    pub response: ::core::option::Option<call_ack::Response>,
}
pub mod call_ack {
    #[derive(Clone, PartialEq, Eq, Hash, ::prost::Oneof)]
    pub enum Response {
        #[prost(string, tag = "1")]
        Error(::prost::alloc::string::String),
    }
}

#[derive(Clone, PartialEq, ::prost::Message)]
pub struct HostCallCompletion {
    #[prost(oneof = "host_call_completion::Outcome", tags = "1, 2, 3, 4, 5")]
    pub outcome: ::core::option::Option<host_call_completion::Outcome>,
}
pub mod host_call_completion {
    #[derive(Clone, PartialEq, ::prost::Oneof)]
    pub enum Outcome {
        #[prost(message, tag = "1")]
        Returned(super::InboundValue),
        #[prost(message, tag = "2")]
        Thrown(super::InboundValue),
        #[prost(message, tag = "3")]
        Raised(super::HostException),
        #[prost(string, tag = "4")]
        ContractViolation(::prost::alloc::string::String),
        #[prost(string, tag = "5")]
        BridgeFailure(::prost::alloc::string::String),
    }
}
#[derive(Clone, PartialEq, Eq, Hash, ::prost::Message)]
pub struct HostException {
    #[prost(string, tag = "1")]
    pub message: ::prost::alloc::string::String,
    #[prost(string, tag = "2")]
    pub class_name: ::prost::alloc::string::String,
    #[prost(string, tag = "3")]
    pub language: ::prost::alloc::string::String,
    #[prost(string, optional, tag = "4")]
    pub traceback: ::core::option::Option<::prost::alloc::string::String>,
    #[prost(uint64, tag = "5")]
    pub handle: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ::prost::Enumeration)]
#[repr(i32)]
pub enum TraceMode {
    Unspecified = 0,
    Hidden = 1,
    Timing = 2,
    Span = 3,
}
impl TraceMode {
    pub fn as_str_name(&self) -> &'static str {
        match self {
            Self::Unspecified => "TRACE_MODE_UNSPECIFIED",
            Self::Hidden => "TRACE_MODE_HIDDEN",
            Self::Timing => "TRACE_MODE_TIMING",
            Self::Span => "TRACE_MODE_SPAN",
        }
    }
    pub fn from_str_name(value: &str) -> ::core::option::Option<Self> {
        match value {
            "TRACE_MODE_UNSPECIFIED" => Some(Self::Unspecified),
            "TRACE_MODE_HIDDEN" => Some(Self::Hidden),
            "TRACE_MODE_TIMING" => Some(Self::Timing),
            "TRACE_MODE_SPAN" => Some(Self::Span),
            _ => None,
        }
    }
}
