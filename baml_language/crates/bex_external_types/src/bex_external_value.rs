pub use baml_type::{RuntimeTy, TypeName, WireHead};
use indexmap::IndexMap;

pub type WireTy = baml_type::WireTy<crate::Handle>;
pub type WireFunctionParamTy = baml_type::RealizedFunctionParamTy<WireHead<crate::Handle>>;

pub type AnnotationTy = baml_type::WireTy<std::convert::Infallible>;

#[derive(Clone, Debug, PartialEq)]
pub struct UnionMetadata {
    pub name: Option<String>,

    pub is_optional: bool,

    pub is_single_pattern: bool,

    pub union_type: WireTy,

    pub selected_option: WireTy,
}

impl UnionMetadata {
    pub fn new(union_type: WireTy, selected_option: WireTy) -> Self {
        let (is_optional, is_single_pattern) = match &union_type {
            WireTy::Union(members) => {
                let is_optional = members.iter().any(WireTy::is_null);
                let non_null_count = members.iter().filter(|member| !member.is_null()).count();
                (is_optional, non_null_count == 1)
            }
            _ => (false, false),
        };

        Self {
            name: None,
            is_optional,
            is_single_pattern,
            union_type,
            selected_option,
        }
    }
}

#[derive(Clone)]
pub struct CancelTokenCapability {
    pub state: std::sync::Arc<bex_vm_types::cancellation::CancelTokenState>,
    pub ty: AnnotationTy,
    issuer: std::sync::Weak<dyn crate::WeakHeapRef>,
}

impl CancelTokenCapability {
    pub fn new(
        state: std::sync::Arc<bex_vm_types::cancellation::CancelTokenState>,
        ty: AnnotationTy,
        issuer: &std::sync::Arc<dyn crate::WeakHeapRef>,
    ) -> Self {
        Self {
            state,
            ty,
            issuer: std::sync::Arc::downgrade(issuer),
        }
    }

    pub fn issued_by(&self, heap: &std::sync::Arc<dyn crate::WeakHeapRef>) -> bool {
        std::ptr::addr_eq(self.issuer.as_ptr(), std::sync::Arc::as_ptr(heap))
    }
}

impl std::fmt::Debug for CancelTokenCapability {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CancelTokenCapability")
            .field("ty", &self.ty)
            .finish_non_exhaustive()
    }
}

impl PartialEq for CancelTokenCapability {
    fn eq(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.state, &other.state)
            && std::ptr::addr_eq(self.issuer.as_ptr(), other.issuer.as_ptr())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum BexExternalAdt {
    Type(baml_type::RuntimeTy<baml_type::TaggedTypeName>),
    WireType(WireTy),
    PromptAst(std::sync::Arc<bex_vm_types::PromptAst>),
    Media(std::sync::Arc<bex_vm_types::MediaValue>),
    CancelToken(CancelTokenCapability),
    TaggedHeapHandle {
        kind: TaggedHeapHandleKind,
        ty: AnnotationTy,
        heap_handle: crate::Handle,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TaggedHeapHandleKind {
    Callable,
    Stream,
    FunctionSpec,
    RuntimeValue,
    TraceControl(TraceControl),
}

#[derive(Clone, Debug)]
pub enum TraceControl {
    Options(bex_vm_types::payload::TraceOptions),
    Reservation(bex_vm_types::payload::ReservedSpan),
}

impl TraceControl {
    pub fn of(payload: &bex_vm_types::RustPayload) -> Option<Self> {
        use bex_vm_types::RustPayload;
        match payload {
            RustPayload::TraceOptions(options) => {
                Some(Self::Options(std::sync::Arc::clone(options)))
            }
            RustPayload::ReservedSpan(reservation) => {
                Some(Self::Reservation(std::sync::Arc::clone(reservation)))
            }
            RustPayload::Foreign(_)
            | RustPayload::DefaultHasher(_)
            | RustPayload::Sha256(_)
            | RustPayload::Aes256GcmSiv(_)
            | RustPayload::Aes128GcmSiv(_)
            | RustPayload::ChaCha20Poly1305(_)
            | RustPayload::XChaCha20Poly1305(_)
            | RustPayload::Regex(_)
            | RustPayload::CsvRecord(_)
            | RustPayload::Semaphore(_)
            | RustPayload::Permit(_)
            | RustPayload::Ticket(_)
            | RustPayload::CancelToken(_)
            | RustPayload::SpanId(_)
            | RustPayload::File(_)
            | RustPayload::Glob(_)
            | RustPayload::TcpStream(_)
            | RustPayload::TcpListener(_)
            | RustPayload::UdpSocket(_)
            | RustPayload::Xoshiro256PlusPlus(_)
            | RustPayload::ChaCha20(_)
            | RustPayload::InterfaceWitness(_)
            | RustPayload::CsvReader(_)
            | RustPayload::CsvWriter(_)
            | RustPayload::ClassBuilder(_)
            | RustPayload::ChildProcess(_)
            | RustPayload::ReadPipe(_)
            | RustPayload::WritePipe(_)
            | RustPayload::WebSocket(_)
            | RustPayload::HttpBody(_)
            | RustPayload::SseStream(_)
            | RustPayload::HttpServer(_)
            | RustPayload::TlsKeys(_)
            | RustPayload::HostValue(_)
            | RustPayload::Prompt(_)
            | RustPayload::OutputFormat(_)
            | RustPayload::Lock(_) => None,
        }
    }
}

impl PartialEq for TraceControl {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Options(lhs), Self::Options(rhs)) => std::sync::Arc::ptr_eq(lhs, rhs),
            (Self::Options(_), _) => false,
            (Self::Reservation(lhs), Self::Reservation(rhs)) => std::sync::Arc::ptr_eq(lhs, rhs),
            (Self::Reservation(_), _) => false,
        }
    }
}

impl Eq for TraceControl {}

#[derive(Clone, Default)]
pub enum BexExternalValue {
    #[default]
    Null,

    Int(i64),

    Bigint(num_bigint::BigInt),

    Float(f64),

    Bool(bool),

    String(bex_str::BexStr),

    Array {
        element_type: WireTy,
        items: Vec<BexExternalValue>,
    },

    Map {
        key_type: WireTy,
        value_type: WireTy,
        entries: IndexMap<String, BexExternalValue>,
    },

    Tuple {
        element_types: Vec<WireTy>,
        items: Vec<BexExternalValue>,
    },

    Instance {
        class_name: String,
        type_args: Vec<WireTy>,
        fields: IndexMap<String, BexExternalValue>,
    },

    Variant {
        enum_name: String,
        variant_name: String,
    },

    Union {
        value: Box<BexExternalValue>,
        metadata: UnionMetadata,
    },

    Uint8Array(Vec<u8>),

    Handle(crate::Handle),

    Adt(BexExternalAdt),

    HostValue(std::sync::Arc<bex_resource_types::HostValueArc>),

    HostCallable {
        handle: std::sync::Arc<bex_resource_types::HostValueArc>,
        params: Box<[WireFunctionParamTy]>,
        ret: Box<WireTy>,
        throws: Box<WireTy>,
    },
}

impl std::fmt::Debug for BexExternalValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Null => write!(f, "Null"),
            Self::Int(v) => f.debug_tuple("Int").field(v).finish(),
            Self::Bigint(v) => f.debug_tuple("Bigint").field(v).finish(),
            Self::Float(v) => f.debug_tuple("Float").field(v).finish(),
            Self::Bool(v) => f.debug_tuple("Bool").field(v).finish(),
            Self::String(v) => f.debug_tuple("String").field(v).finish(),
            Self::Array {
                element_type,
                items,
            } => f
                .debug_struct("Array")
                .field("element_type", element_type)
                .field("items", items)
                .finish(),
            Self::Tuple {
                element_types,
                items,
            } => f
                .debug_struct("Tuple")
                .field("element_types", element_types)
                .field("items", items)
                .finish(),
            Self::Map {
                key_type,
                value_type,
                entries,
            } => f
                .debug_struct("Map")
                .field("key_type", key_type)
                .field("value_type", value_type)
                .field("entries", entries)
                .finish(),
            Self::Instance {
                class_name,
                type_args,
                fields,
            } => f
                .debug_struct("Instance")
                .field("class_name", class_name)
                .field("type_args", type_args)
                .field("fields", fields)
                .finish(),
            Self::Variant {
                enum_name,
                variant_name,
            } => f
                .debug_struct("Variant")
                .field("enum_name", enum_name)
                .field("variant_name", variant_name)
                .finish(),
            Self::Union { value, metadata } => f
                .debug_struct("Union")
                .field("value", value)
                .field("metadata", metadata)
                .finish(),
            Self::Uint8Array(v) => f.debug_tuple("Uint8Array").field(v).finish(),
            Self::Handle(v) => f.debug_tuple("Handle").field(v).finish(),
            Self::Adt(v) => f.debug_tuple("Adt").field(v).finish(),
            Self::HostValue(v) => f
                .debug_struct("HostValue")
                .field("key", &v.key)
                .field("kind", &v.kind)
                .finish(),
            Self::HostCallable {
                handle,
                params,
                ret,
                throws,
            } => f
                .debug_struct("HostCallable")
                .field("key", &handle.key)
                .field("params", params)
                .field("ret", ret)
                .field("throws", throws)
                .finish(),
        }
    }
}

impl PartialEq for BexExternalValue {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Null, Self::Null) => true,
            (Self::Int(a), Self::Int(b)) => a == b,
            (Self::Bigint(a), Self::Bigint(b)) => a == b,
            (Self::Float(a), Self::Float(b)) => a == b,
            (Self::Bool(a), Self::Bool(b)) => a == b,
            (Self::String(a), Self::String(b)) => a == b,
            (
                Self::Array {
                    element_type: et1,
                    items: i1,
                },
                Self::Array {
                    element_type: et2,
                    items: i2,
                },
            ) => et1 == et2 && i1 == i2,
            (
                Self::Tuple {
                    element_types: et1,
                    items: i1,
                },
                Self::Tuple {
                    element_types: et2,
                    items: i2,
                },
            ) => et1 == et2 && i1 == i2,
            (
                Self::Map {
                    key_type: k1,
                    value_type: v1,
                    entries: e1,
                },
                Self::Map {
                    key_type: k2,
                    value_type: v2,
                    entries: e2,
                },
            ) => k1 == k2 && v1 == v2 && e1 == e2,
            (
                Self::Instance {
                    class_name: c1,
                    type_args: t1,
                    fields: f1,
                },
                Self::Instance {
                    class_name: c2,
                    type_args: t2,
                    fields: f2,
                },
            ) => c1 == c2 && t1 == t2 && f1 == f2,
            (
                Self::Variant {
                    enum_name: e1,
                    variant_name: v1,
                },
                Self::Variant {
                    enum_name: e2,
                    variant_name: v2,
                },
            ) => e1 == e2 && v1 == v2,
            (
                Self::Union {
                    value: v1,
                    metadata: m1,
                },
                Self::Union {
                    value: v2,
                    metadata: m2,
                },
            ) => v1 == v2 && m1 == m2,
            (Self::Uint8Array(a), Self::Uint8Array(b)) => a == b,
            (Self::Handle(a), Self::Handle(b)) => a == b,
            (Self::Adt(a), Self::Adt(b)) => a == b,
            (Self::HostValue(a), Self::HostValue(b)) => a.key == b.key && a.kind == b.kind,
            (
                Self::HostCallable {
                    handle: a,
                    params: a_params,
                    ret: a_ret,
                    throws: a_throws,
                },
                Self::HostCallable {
                    handle: b,
                    params: b_params,
                    ret: b_ret,
                    throws: b_throws,
                },
            ) => {
                a.key == b.key
                    && a.kind == b.kind
                    && a_params == b_params
                    && a_ret == b_ret
                    && a_throws == b_throws
            }
            _ => false,
        }
    }
}

impl BexExternalAdt {
    pub fn type_name(&self) -> &'static str {
        match self {
            BexExternalAdt::Type(_) | BexExternalAdt::WireType(_) => "type",
            BexExternalAdt::PromptAst(_) => "prompt_ast",
            BexExternalAdt::Media(_) => "media",
            BexExternalAdt::CancelToken(_) => "cancel_token",
            BexExternalAdt::TaggedHeapHandle { .. } => "tagged_heap_handle",
        }
    }
}

impl BexExternalValue {
    pub fn union(
        value: BexExternalValue,
        members: impl IntoIterator<Item = WireTy>,
        selected: WireTy,
    ) -> Self {
        let union_type = WireTy::Union(members.into_iter().collect());
        BexExternalValue::Union {
            value: Box::new(value),
            metadata: UnionMetadata::new(union_type, selected),
        }
    }

    pub fn variant(enum_name: impl Into<String>, variant_name: impl Into<String>) -> Self {
        BexExternalValue::Variant {
            enum_name: enum_name.into(),
            variant_name: variant_name.into(),
        }
    }

    pub fn instance(
        class_name: impl Into<String>,
        fields: IndexMap<&str, BexExternalValue>,
    ) -> Self {
        Self::instance_generic(class_name, vec![], fields)
    }

    pub fn instance_generic(
        class_name: impl Into<String>,
        type_args: Vec<WireTy>,
        fields: IndexMap<&str, BexExternalValue>,
    ) -> Self {
        BexExternalValue::Instance {
            class_name: class_name.into(),
            type_args,
            fields: fields
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect(),
        }
    }

    pub fn type_name(&self) -> &'static str {
        match self {
            BexExternalValue::Null => "null",
            BexExternalValue::Int(_) => "int",
            BexExternalValue::Bigint(_) => "bigint",
            BexExternalValue::Float(_) => "float",
            BexExternalValue::Bool(_) => "bool",
            BexExternalValue::String(_) => "string",
            BexExternalValue::Array { .. } => "array",
            BexExternalValue::Map { .. } => "map",
            BexExternalValue::Tuple { .. } => "tuple",
            BexExternalValue::Instance { .. } => "instance",
            BexExternalValue::Variant { .. } => "variant",
            BexExternalValue::Union { .. } => "union",
            BexExternalValue::Uint8Array(_) => "uint8array",
            BexExternalValue::Adt(adt) => adt.type_name(),
            BexExternalValue::Handle(_) => "handle",
            BexExternalValue::HostValue(_) => "host_value",
            BexExternalValue::HostCallable { .. } => "host_callable",
        }
    }

    #[must_use]
    pub fn into_host_value(self) -> Self {
        match self {
            BexExternalValue::Union { value, .. } => value.into_host_value(),
            BexExternalValue::Array {
                element_type,
                items,
            } => BexExternalValue::Array {
                element_type,
                items: items.into_iter().map(Self::into_host_value).collect(),
            },
            BexExternalValue::Tuple {
                element_types,
                items,
            } => BexExternalValue::Tuple {
                element_types,
                items: items.into_iter().map(Self::into_host_value).collect(),
            },
            BexExternalValue::Map {
                key_type,
                value_type,
                entries,
            } => BexExternalValue::Map {
                key_type,
                value_type,
                entries: entries
                    .into_iter()
                    .map(|(key, value)| (key, value.into_host_value()))
                    .collect(),
            },
            BexExternalValue::Instance {
                class_name,
                type_args,
                fields,
            } => BexExternalValue::Instance {
                class_name,
                type_args,
                fields: fields
                    .into_iter()
                    .map(|(key, value)| (key, value.into_host_value()))
                    .collect(),
            },
            BexExternalValue::Null
            | BexExternalValue::Int(_)
            | BexExternalValue::Bigint(_)
            | BexExternalValue::Float(_)
            | BexExternalValue::Bool(_)
            | BexExternalValue::String(_)
            | BexExternalValue::Variant { .. }
            | BexExternalValue::Uint8Array(_)
            | BexExternalValue::Handle(_)
            | BexExternalValue::Adt(_)
            | BexExternalValue::HostValue(_)
            | BexExternalValue::HostCallable { .. } => self,
        }
    }

    pub fn as_string(&self) -> Option<bex_str::BexStr> {
        match self {
            BexExternalValue::String(value) => Some(value.clone()),
            BexExternalValue::Union { value, .. } => value.as_string(),
            _ => None,
        }
    }

    pub fn render_readable(&self) -> String {
        match self {
            BexExternalValue::Null => "null".to_string(),
            BexExternalValue::Int(i) => i.to_string(),
            BexExternalValue::Bigint(i) => i.to_string(),
            BexExternalValue::Float(f) => {
                let s = f.to_string();
                if s.contains('.') || !f.is_finite() {
                    s
                } else {
                    format!("{s}.0")
                }
            }
            BexExternalValue::Bool(b) => b.to_string(),
            BexExternalValue::String(s) => format!("{s:?}"),
            BexExternalValue::Array { items, .. } => {
                let inner: Vec<String> = items.iter().map(Self::render_readable).collect();
                format!("[{}]", inner.join(", "))
            }
            BexExternalValue::Tuple { items, .. } => {
                let inner: Vec<String> = items.iter().map(Self::render_readable).collect();
                if inner.len() == 1 {
                    format!("({},)", inner[0])
                } else {
                    format!("({})", inner.join(", "))
                }
            }
            BexExternalValue::Map { entries, .. } => {
                let inner: Vec<String> = entries
                    .iter()
                    .map(|(k, v)| format!("{k:?}: {}", v.render_readable()))
                    .collect();
                format!("{{{}}}", inner.join(", "))
            }
            BexExternalValue::Instance {
                class_name, fields, ..
            } => {
                let inner: Vec<String> = fields
                    .iter()
                    .map(|(k, v)| format!("{k}: {}", v.render_readable()))
                    .collect();
                if class_name.is_empty() {
                    format!("{{{}}}", inner.join(", "))
                } else {
                    format!("{class_name} {{{}}}", inner.join(", "))
                }
            }
            BexExternalValue::Variant { variant_name, .. } => variant_name.clone(),
            BexExternalValue::Union { value, .. } => value.render_readable(),
            BexExternalValue::Uint8Array(bytes) => format!("<bytes:{}>", bytes.len()),
            BexExternalValue::Adt(BexExternalAdt::PromptAst(ast)) => ast.render_text(),
            _ => format!("{self:?}"),
        }
    }
}

impl From<i64> for BexExternalValue {
    fn from(value: i64) -> Self {
        BexExternalValue::Int(value)
    }
}

impl From<f64> for BexExternalValue {
    fn from(value: f64) -> Self {
        BexExternalValue::Float(value)
    }
}

impl From<bool> for BexExternalValue {
    fn from(value: bool) -> Self {
        BexExternalValue::Bool(value)
    }
}

impl From<crate::Handle> for BexExternalValue {
    fn from(value: crate::Handle) -> Self {
        BexExternalValue::Handle(value)
    }
}

impl From<String> for BexExternalValue {
    fn from(value: String) -> Self {
        BexExternalValue::String(bex_str::BexStr::from(value))
    }
}

impl From<&str> for BexExternalValue {
    fn from(value: &str) -> Self {
        BexExternalValue::String(bex_str::BexStr::from(value))
    }
}

pub trait AsBexExternalValue {
    fn into_bex_external_value(self) -> BexExternalValue;
}

impl AsBexExternalValue for BexExternalValue {
    fn into_bex_external_value(self) -> BexExternalValue {
        self
    }
}

impl AsBexExternalValue for () {
    fn into_bex_external_value(self) -> BexExternalValue {
        BexExternalValue::Null
    }
}

impl AsBexExternalValue for i64 {
    fn into_bex_external_value(self) -> BexExternalValue {
        BexExternalValue::Int(self)
    }
}

impl AsBexExternalValue for f64 {
    fn into_bex_external_value(self) -> BexExternalValue {
        BexExternalValue::Float(self)
    }
}

impl AsBexExternalValue for String {
    fn into_bex_external_value(self) -> BexExternalValue {
        BexExternalValue::String(bex_str::BexStr::from(self))
    }
}

impl AsBexExternalValue for bool {
    fn into_bex_external_value(self) -> BexExternalValue {
        BexExternalValue::Bool(self)
    }
}

impl AsBexExternalValue for std::sync::Arc<num_bigint::BigInt> {
    fn into_bex_external_value(self) -> BexExternalValue {
        BexExternalValue::Bigint(std::sync::Arc::unwrap_or_clone(self))
    }
}

impl AsBexExternalValue for baml_type::RuntimeTy<baml_type::TaggedTypeName> {
    fn into_bex_external_value(self) -> BexExternalValue {
        BexExternalValue::Adt(BexExternalAdt::Type(self))
    }
}

impl<T: AsBexExternalValue> AsBexExternalValue for Option<T> {
    fn into_bex_external_value(self) -> BexExternalValue {
        match self {
            Some(v) => v.into_bex_external_value(),
            None => BexExternalValue::Null,
        }
    }
}

impl AsBexExternalValue for indexmap::IndexMap<String, String> {
    fn into_bex_external_value(self) -> BexExternalValue {
        BexExternalValue::Map {
            key_type: WireTy::string(),
            value_type: WireTy::string(),
            entries: self
                .into_iter()
                .map(|(k, v)| (k, v.into_bex_external_value()))
                .collect(),
        }
        .into_bex_external_value()
    }
}

impl AsBexExternalValue for indexmap::IndexMap<String, BexExternalValue> {
    fn into_bex_external_value(self) -> BexExternalValue {
        BexExternalValue::Map {
            key_type: WireTy::string(),
            value_type: WireTy::unknown(),
            entries: self,
        }
        .into_bex_external_value()
    }
}

impl AsBexExternalValue for Vec<String> {
    fn into_bex_external_value(self) -> BexExternalValue {
        BexExternalValue::Array {
            element_type: WireTy::string(),
            items: self
                .into_iter()
                .map(|s| BexExternalValue::String(bex_str::BexStr::from(s)))
                .collect(),
        }
        .into_bex_external_value()
    }
}

impl AsBexExternalValue for Vec<u8> {
    fn into_bex_external_value(self) -> BexExternalValue {
        BexExternalValue::Uint8Array(self)
    }
}

pub fn payload_value(payload: &bex_vm_types::RustPayload) -> Option<BexExternalValue> {
    use bex_vm_types::RustPayload;
    match payload {
        RustPayload::Prompt(prompt) => Some(BexExternalValue::Adt(BexExternalAdt::PromptAst(
            std::sync::Arc::clone(prompt),
        ))),
        RustPayload::HostValue(host) => {
            Some(BexExternalValue::HostValue(std::sync::Arc::clone(host)))
        }
        RustPayload::Foreign(_)
        | RustPayload::DefaultHasher(_)
        | RustPayload::Sha256(_)
        | RustPayload::Aes256GcmSiv(_)
        | RustPayload::Aes128GcmSiv(_)
        | RustPayload::ChaCha20Poly1305(_)
        | RustPayload::XChaCha20Poly1305(_)
        | RustPayload::Regex(_)
        | RustPayload::CsvRecord(_)
        | RustPayload::Semaphore(_)
        | RustPayload::Permit(_)
        | RustPayload::Ticket(_)
        | RustPayload::CancelToken(_)
        | RustPayload::SpanId(_)
        | RustPayload::TraceOptions(_)
        | RustPayload::ReservedSpan(_)
        | RustPayload::File(_)
        | RustPayload::Glob(_)
        | RustPayload::OutputFormat(_)
        | RustPayload::Lock(_)
        | RustPayload::TcpStream(_)
        | RustPayload::TcpListener(_)
        | RustPayload::UdpSocket(_)
        | RustPayload::Xoshiro256PlusPlus(_)
        | RustPayload::ChaCha20(_)
        | RustPayload::InterfaceWitness(_)
        | RustPayload::CsvReader(_)
        | RustPayload::CsvWriter(_)
        | RustPayload::ClassBuilder(_)
        | RustPayload::ChildProcess(_)
        | RustPayload::ReadPipe(_)
        | RustPayload::WritePipe(_)
        | RustPayload::WebSocket(_)
        | RustPayload::HttpBody(_)
        | RustPayload::SseStream(_)
        | RustPayload::HttpServer(_)
        | RustPayload::TlsKeys(_) => None,
    }
}

#[cfg(test)]
mod render_readable_tests {
    use super::*;

    #[test]
    fn instance_renders_class_and_fields_not_debug() {
        let value = BexExternalValue::instance(
            "baml.errors.Io",
            IndexMap::from([("message", BexExternalValue::from("boom"))]),
        );
        assert_eq!(
            value.render_readable(),
            r#"baml.errors.Io {message: "boom"}"#
        );
    }

    #[test]
    fn generic_instance_omits_type_args_and_never_leaks_debug() {
        let inner = BexExternalValue::instance(
            "baml.errors.Io",
            IndexMap::from([("message", BexExternalValue::from("boom"))]),
        );
        let value = BexExternalValue::instance_generic(
            "baml.future.AllFailed",
            vec![WireTy::static_class("baml.errors.Io")],
            IndexMap::from([(
                "errors",
                BexExternalValue::Array {
                    element_type: WireTy::static_class("baml.errors.Io"),
                    items: vec![inner],
                },
            )]),
        );

        let rendered = value.render_readable();
        assert!(
            rendered.starts_with("baml.future.AllFailed {"),
            "unexpected render: {rendered}"
        );
        assert!(
            rendered.contains(r#"errors: [baml.errors.Io {message: "boom"}]"#),
            "unexpected render: {rendered}"
        );
        for leak in ["Instance {", "QualifiedTypeName", "Class("] {
            assert!(!rendered.contains(leak), "leaked `{leak}` in: {rendered}");
        }
    }

    #[test]
    #[allow(clippy::default_trait_access)]
    fn prompt_ast_renders_readable_text_not_debug() {
        use std::sync::Arc;

        use bex_vm_types::{PromptAst, PromptAstSimple};

        let message = |role: &str, text: &str| {
            Arc::new(PromptAst::Message {
                role: role.to_string(),
                content: Arc::new(PromptAstSimple::String(text.to_string())),
                metadata: Default::default(),
            })
        };
        let ast = Arc::new(PromptAst::Vec(vec![
            message("system", "You are helpful."),
            message("user", "Hi!"),
        ]));
        let value = BexExternalValue::Adt(BexExternalAdt::PromptAst(ast));

        let rendered = value.render_readable();
        assert_eq!(rendered, "[system]\nYou are helpful.\n\n[user]\nHi!");
        for leak in ["Adt(", "PromptAst(", "Message {", "String(", "Null"] {
            assert!(!rendered.contains(leak), "leaked `{leak}` in: {rendered}");
        }
    }
}
