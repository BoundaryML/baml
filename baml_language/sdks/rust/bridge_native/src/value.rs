//! Values whose type is not known statically: BAML `unknown`, thrown values,
//! and panics.
//!
//! Format v7 wire values are flat self-describing slots (`tag::*`): scalars,
//! enums, host values, and `REF_HANDLE`s for heap objects (`instance`, `list`,
//! `map`, `tuple`, `string`, `bytes`, `bigint`, `function`, `future`, `object`).
//! Panics cross as flat `PANIC_RECORD` (or `STRING` / scalar) slots without
//! issuing heap handles.

use std::sync::Arc;

use num_bigint::BigInt;
use serde_json::Value as Json;

use super::{
    error::DecodeError,
    function::Handle,
    host::HostValue,
    library::{Linked, TypeKind},
    realized_ty::RealizedTy,
    wire::{Reader, Writer, tag},
};

/// A BAML value of a type known only at run time.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    String(String),
    Bytes(Vec<u8>),
    BigInt(BigInt),
    List(Vec<Value>),
    /// Entries in insertion order. Keys are values, so a `Vec` of pairs.
    Map(Vec<(Value, Value)>),
    Tuple(Vec<Value>),
    /// A class instance: its qualified name (`ns.Name`, or
    /// `package.ns.Name` for library types) and its fields in order.
    Instance {
        class: String,
        fields: Vec<(String, Value)>,
    },
    /// An enum value: the enum's qualified name and the variant's name.
    Enum {
        name: String,
        variant: String,
    },
    /// An instance of an opaque class (a file, a class with a private
    /// field): its class and its handle.
    Object {
        class: String,
        handle: Handle,
    },
    /// A function value or a future inside an `unknown`: it can be released,
    /// not called or sent back. `kind` is `0` function, `1` future, `2` object.
    Handle {
        handle: Handle,
        kind: u8,
    },
    /// A Format v7 self-describing ref handle (tag 10): `id`, `kind`, `type_id`
    /// (nominal `describe_type_id` when available, else `rtid`), `class`, and
    /// its exact concrete [`RealizedTy`].
    RefHandle {
        handle: Handle,
        kind: u8,
        type_id: u32,
        class: Option<String>,
        realized_ty: Option<Arc<RealizedTy>>,
    },
    /// A `baml.host.Value`.
    HostValue(HostValue),
}

impl Value {
    /// The concrete [`RealizedTy`] of a dynamic handle value, when available.
    pub fn realized_ty(&self) -> Option<&RealizedTy> {
        match self {
            Value::RefHandle { realized_ty, .. } => realized_ty.as_deref(),
            _ => None,
        }
    }

    /// The class name of an instance (or the enum name of an enum value).
    pub fn class_name(&self) -> Option<&str> {
        match self {
            Value::Instance { class, .. } | Value::Object { class, .. } => Some(class),
            Value::RefHandle { class, .. } => class.as_deref(),
            Value::Enum { name, .. } => Some(name),
            _ => None,
        }
    }

    /// A field of an instance.
    pub fn field(&self, name: &str) -> Option<&Value> {
        match self {
            Value::Instance { fields, .. } => {
                fields.iter().find(|(n, _)| n == name).map(|(_, v)| v)
            }
            _ => None,
        }
    }

    /// The string a string value holds.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::String(s) => Some(s),
            _ => None,
        }
    }

    /// A message for people, as today's back end words it: a string's
    /// text, an instance's `message` field, else `<qualified class>`, and
    /// `<non-class error value>` for any other value.
    pub(crate) fn message(&self) -> String {
        match self {
            Value::String(s) => s.clone(),
            Value::Instance { class, .. } => match self.field("message").and_then(Value::as_str) {
                Some(m) => m.to_string(),
                None => format!("<{}>", error_class(class)),
            },
            Value::Object { class, .. } => format!("<{}>", error_class(class)),
            Value::RefHandle {
                class: Some(class), ..
            } => format!("<{}>", error_class(class)),
            _ => "<non-class error value>".to_string(),
        }
    }

    /// The class name an error reports, as today's back end names it: only
    /// for a class instance, with the program's own types under `user.`.
    pub(crate) fn error_class_name(&self) -> Option<String> {
        match self {
            Value::Instance { class, .. } | Value::Object { class, .. } => Some(error_class(class)),
            Value::RefHandle {
                class: Some(class), ..
            } => Some(error_class(class)),
            _ => None,
        }
    }
}

/// A class's fully qualified name as today's back end gives it: the
/// library's types keep their package (`baml.panics.DivisionByZero`); the
/// library names the program's own types without one (`OtherError`,
/// `ns.Name`), and today's back end puts them under `user.`.
fn error_class(class: &str) -> String {
    if class.starts_with("baml.") || class.starts_with("user.") {
        class.to_string()
    } else {
        format!("user.{class}")
    }
}

/// A type as `baml_lib_describe` reports it (used for load-time shape checks).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum DescribedTy {
    Int,
    Float,
    Bool,
    Null,
    String,
    Bytes,
    BigInt,
    Literal(Json),
    /// A bigint literal (`5n`), its value in decimal.
    BigIntLiteral(String),
    /// `baml.host.Value`.
    HostValue,
    /// A function type. `params` is `None` where `describe` writes the
    /// type without its parts.
    Function {
        params: Option<Vec<DescribedTy>>,
        returns: Box<DescribedTy>,
        throws: Box<DescribedTy>,
    },
    Future(Box<DescribedTy>, Box<DescribedTy>),
    Class(u32),
    /// An instantiated generic class (`Box<int>`).
    Generic(u32, Vec<DescribedTy>),
    /// The i-th type parameter of the enclosing generic function or class
    /// (`{"kind": "erased", "type_param": i}`).
    TypeParam(u32),
    Enum(u32),
    /// A single enum variant type (`Color.Red`).
    EnumVariant(u32, u32),
    /// An interface type (`Animal`), preserving its `describe` id.
    Interface(u32),
    Optional(Box<DescribedTy>),
    List(Box<DescribedTy>),
    Map(Box<DescribedTy>, Box<DescribedTy>),
    Tuple(Vec<DescribedTy>),
    Union(Vec<DescribedTy>),
    /// `unknown` and interfaces.
    Dynamic,
    /// Anything else.
    Other(String),
}

impl DescribedTy {
    pub(crate) fn parse(ty: &Json) -> Self {
        let kind = ty["kind"].as_str().unwrap_or("");
        let id = || u32::try_from(ty["id"].as_u64().unwrap_or(u64::MAX)).unwrap_or(u32::MAX);
        match kind {
            "int" => Self::Int,
            "float" => Self::Float,
            "bool" => Self::Bool,
            "null" => Self::Null,
            "string" => Self::String,
            "bytes" | "uint8array" => Self::Bytes,
            "bigint" => Self::BigInt,
            "literal" if ty["bigint"].as_bool() == Some(true) => {
                Self::BigIntLiteral(ty["value"].as_str().unwrap_or("").to_string())
            }
            "literal" => Self::Literal(ty["value"].clone()),
            "class" => match ty["args"].as_array() {
                Some(args) if !args.is_empty() => {
                    Self::Generic(id(), args.iter().map(Self::parse).collect())
                }
                _ => Self::Class(id()),
            },
            "erased" if ty["type_param"].is_u64() => Self::TypeParam(
                u32::try_from(ty["type_param"].as_u64().unwrap_or(u64::MAX)).unwrap_or(u32::MAX),
            ),
            "enum" => match ty["variant"].as_u64().and_then(|v| u32::try_from(v).ok()) {
                Some(variant) => Self::EnumVariant(id(), variant),
                None => Self::Enum(id()),
            },
            "optional" => Self::Optional(Box::new(Self::parse(&ty["of"]))),
            "list" => Self::List(Box::new(Self::parse(&ty["of"]))),
            "map" => Self::Map(
                Box::new(Self::parse(&ty["key"])),
                Box::new(Self::parse(&ty["value"])),
            ),
            "tuple" => Self::Tuple(
                ty["items"]
                    .as_array()
                    .map(|items| items.iter().map(Self::parse).collect())
                    .unwrap_or_default(),
            ),
            "union" => Self::Union(
                ty["members"]
                    .as_array()
                    .map(|items| items.iter().map(Self::parse).collect())
                    .unwrap_or_default(),
            ),
            "interface" => match ty["id"].as_u64().and_then(|v| u32::try_from(v).ok()) {
                Some(iface_id) => Self::Interface(iface_id),
                None => Self::Dynamic,
            },
            "unknown" => Self::Dynamic,
            "host_value" => Self::HostValue,
            "function" => {
                let parts = if ty.get("signature").is_some_and(Json::is_object) {
                    &ty["signature"]
                } else {
                    ty
                };
                Self::Function {
                    params: parts["params"]
                        .as_array()
                        .map(|items| items.iter().map(Self::parse).collect()),
                    returns: Box::new(Self::parse(&parts["returns"])),
                    throws: Box::new(Self::parse(&parts["throws"])),
                }
            }
            "future" => Self::Future(
                Box::new(Self::parse(&ty["of"])),
                Box::new(Self::parse(&ty["throws"])),
            ),
            "never" => Self::Other("never".to_string()),
            other => Self::Other(other.to_string()),
        }
    }

    /// Serializes this type back into the `describe` JSON schema accepted by
    /// `baml_lib_alloc_typed`.
    pub(crate) fn to_describe_json(&self) -> Json {
        match self {
            Self::Int => serde_json::json!({"kind": "int"}),
            Self::Float => serde_json::json!({"kind": "float"}),
            Self::Bool => serde_json::json!({"kind": "bool"}),
            Self::Null => serde_json::json!({"kind": "null"}),
            Self::String => serde_json::json!({"kind": "string"}),
            Self::Bytes => serde_json::json!({"kind": "bytes"}),
            Self::BigInt => serde_json::json!({"kind": "bigint"}),
            Self::Literal(v) => serde_json::json!({"kind": "literal", "value": v}),
            Self::BigIntLiteral(v) => {
                serde_json::json!({"kind": "literal", "value": v, "bigint": true})
            }
            Self::HostValue => serde_json::json!({"kind": "host_value"}),
            Self::Function {
                params: Some(params),
                returns,
                throws,
            } => serde_json::json!({
                "kind": "function",
                "params": params.iter().map(Self::to_describe_json).collect::<Vec<_>>(),
                "returns": returns.to_describe_json(),
                "throws": throws.to_describe_json(),
            }),
            Self::Function { params: None, .. } => serde_json::json!({"kind": "unknown"}),
            Self::Future(of, throws) => serde_json::json!({
                "kind": "future",
                "of": of.to_describe_json(),
                "throws": throws.to_describe_json(),
            }),
            Self::Class(id) => serde_json::json!({"kind": "class", "id": id}),
            Self::Generic(id, args) => serde_json::json!({
                "kind": "class",
                "id": id,
                "args": args.iter().map(Self::to_describe_json).collect::<Vec<_>>(),
            }),
            Self::Enum(id) => serde_json::json!({"kind": "enum", "id": id}),
            Self::EnumVariant(id, variant) => serde_json::json!({
                "kind": "enum",
                "id": id,
                "variant": variant,
            }),
            Self::Interface(id) => serde_json::json!({"kind": "interface", "id": id}),
            Self::Optional(inner) => serde_json::json!({
                "kind": "optional",
                "of": inner.to_describe_json(),
            }),
            Self::List(inner) => serde_json::json!({
                "kind": "list",
                "of": inner.to_describe_json(),
            }),
            Self::Map(k, v) => serde_json::json!({
                "kind": "map",
                "key": k.to_describe_json(),
                "value": v.to_describe_json(),
            }),
            Self::Tuple(items) => serde_json::json!({
                "kind": "tuple",
                "items": items.iter().map(Self::to_describe_json).collect::<Vec<_>>(),
            }),
            Self::Union(members) => serde_json::json!({
                "kind": "union",
                "members": members.iter().map(Self::to_describe_json).collect::<Vec<_>>(),
            }),
            Self::Other(kind) if kind == "never" || kind == "type" => {
                serde_json::json!({"kind": kind})
            }
            Self::TypeParam(_) | Self::Dynamic | Self::Other(_) => {
                serde_json::json!({"kind": "unknown"})
            }
        }
    }
}

/// Reads one flat Format v7 slot.
pub fn decode_dynamic(r: &mut Reader<'_>) -> Result<Value, DecodeError> {
    let linked = r.linked();
    let t = r.u8()?;
    Ok(match t {
        tag::NULL => Value::Null,
        tag::BOOL => Value::Bool(r.bool()?),
        tag::INT => Value::Int(r.i64()?),
        tag::FLOAT => Value::Float(r.f64()?),
        tag::STRING => Value::String(r.string()?),
        tag::BYTES => Value::Bytes(r.bytes()?),
        tag::BIGINT => Value::BigInt(r.bigint()?),
        tag::ENUM => {
            let id = r.u32()?;
            let index = r.u32()?;
            enum_value(linked, id, index)?
        }
        tag::UNLISTED_ENUM => Value::Enum {
            name: r.string()?,
            variant: r.string()?,
        },
        tag::HANDLE => Value::Handle {
            handle: r.handle()?,
            kind: super::handles::handle_kind::OBJECT,
        },
        tag::REF_HANDLE => {
            let id_pos = r.position();
            let hid = r.u64()?;
            let kind = r.u8()?;
            let rtid = r.u32()?;
            let realized_ty = r.resolve_handle_ty(hid, rtid).ok();
            let handle = r.adopt_handle(id_pos, hid)?;
            ref_handle_value(linked, handle, kind, rtid, realized_ty)
        }
        tag::HOST_VALUE => {
            let token = r.u64()?;
            Value::HostValue(HostValue::from_token(token)?)
        }
        tag::TYPE => Value::String(r.string()?),
        tag::PANIC_RECORD => {
            let class = r.string()?;
            let n = r.count()?;
            let mut fields = Vec::with_capacity(r.capacity(n));
            for _ in 0..n {
                let name = r.string()?;
                let val = decode_dynamic(r)?;
                fields.push((name, val));
            }
            Value::Instance { class, fields }
        }
        other => return Err(DecodeError::UnknownTag { tag: other }),
    })
}

pub(crate) fn ref_handle_value(
    linked: &Linked,
    handle: Handle,
    kind: u8,
    rtid: u32,
    realized_ty: Option<Arc<RealizedTy>>,
) -> Value {
    let (type_id, class) = match realized_ty.as_deref() {
        Some(
            RealizedTy::Class(head, _) | RealizedTy::Enum(head) | RealizedTy::EnumVariant(head, _),
        ) => (
            head.describe_type_id.unwrap_or(rtid),
            (!head.qualified_name.is_empty()).then(|| head.qualified_name.clone()),
        ),
        _ => {
            let class = if rtid == u32::MAX {
                None
            } else {
                linked.described(rtid).map(|d| d.qualified.clone())
            };
            (rtid, class)
        }
    };
    Value::RefHandle {
        handle,
        kind,
        type_id,
        class,
        realized_ty,
    }
}

fn enum_value(linked: &Linked, id: u32, index: u32) -> Result<Value, DecodeError> {
    let def = linked
        .described(id)
        .ok_or(DecodeError::UnknownTypeId { id })?;
    let TypeKind::Enum(variants) = &def.kind else {
        return Err(DecodeError::WrongType {
            expected: "an enum",
            got: "another type",
        });
    };
    let variant = variants
        .get(index as usize)
        .ok_or_else(|| DecodeError::UnknownEnumVariant {
            enum_fqn: "enum",
            got: format!("{}#{index}", def.qualified),
        })?;
    Ok(Value::Enum {
        name: def.qualified.clone(),
        variant: variant.clone(),
    })
}

fn value_exceeds_depth(value: &Value, depth: usize) -> bool {
    match value {
        Value::List(items) | Value::Tuple(items) => {
            depth >= super::wire::MAX_DEPTH
                || items
                    .iter()
                    .any(|item| value_exceeds_depth(item, depth + 1))
        }
        Value::Map(entries) => {
            depth >= super::wire::MAX_DEPTH
                || entries.iter().any(|(k, v)| {
                    value_exceeds_depth(k, depth + 1) || value_exceeds_depth(v, depth + 1)
                })
        }
        Value::Instance { fields, .. } => {
            depth >= super::wire::MAX_DEPTH
                || fields
                    .iter()
                    .any(|(_, v)| value_exceeds_depth(v, depth + 1))
        }
        _ => false,
    }
}

/// Writes a dynamic [`Value`] as a single flat Format v7 slot.
///
/// Composite values (`List`, `Map`, `Tuple`, `Instance`) are allocated as
/// temporary heap handles via `baml_lib_alloc` / `baml_lib_alloc_typed` and
/// sent as `tag::HANDLE`, pinned until the enclosing call completes.
pub fn encode_dynamic(value: &Value, w: &mut Writer<'_>) {
    if value_exceeds_depth(value, w.depth()) {
        w.fail(super::error::EncodeError::TooDeep {
            limit: super::wire::MAX_DEPTH,
        });
        return;
    }
    encode_dynamic_typed(value, None, w, &RealAlloc);
}

trait DynamicAlloc {
    fn alloc_instance(
        &self,
        linked: &Arc<Linked>,
        id: u32,
        encode_body: impl FnOnce(&mut Writer<'_>),
    ) -> Result<Handle, super::error::HandleError>;

    fn alloc_typed(
        &self,
        linked: &Arc<Linked>,
        type_json: &str,
        encode_body: impl FnOnce(&mut Writer<'_>),
    ) -> Result<Handle, super::error::HandleError>;
}

struct RealAlloc;

impl DynamicAlloc for RealAlloc {
    fn alloc_instance(
        &self,
        linked: &Arc<Linked>,
        id: u32,
        encode_body: impl FnOnce(&mut Writer<'_>),
    ) -> Result<Handle, super::error::HandleError> {
        super::handles::ObjectHandle::alloc(linked, id, encode_body)
            .map(super::handles::ObjectHandle::into_handle)
    }

    fn alloc_typed(
        &self,
        linked: &Arc<Linked>,
        type_json: &str,
        encode_body: impl FnOnce(&mut Writer<'_>),
    ) -> Result<Handle, super::error::HandleError> {
        super::handles::ObjectHandle::alloc_typed(linked, type_json, encode_body)
            .map(super::handles::ObjectHandle::into_handle)
    }
}

fn substitute_described_ty(ty: &DescribedTy, args: &[DescribedTy]) -> DescribedTy {
    match ty {
        DescribedTy::TypeParam(i) => args
            .get(*i as usize)
            .cloned()
            .unwrap_or(DescribedTy::Dynamic),
        DescribedTy::Optional(inner) => {
            DescribedTy::Optional(Box::new(substitute_described_ty(inner, args)))
        }
        DescribedTy::List(inner) => {
            DescribedTy::List(Box::new(substitute_described_ty(inner, args)))
        }
        DescribedTy::Map(k, v) => DescribedTy::Map(
            Box::new(substitute_described_ty(k, args)),
            Box::new(substitute_described_ty(v, args)),
        ),
        DescribedTy::Tuple(items) => DescribedTy::Tuple(
            items
                .iter()
                .map(|t| substitute_described_ty(t, args))
                .collect(),
        ),
        DescribedTy::Union(members) => DescribedTy::Union(
            members
                .iter()
                .map(|t| substitute_described_ty(t, args))
                .collect(),
        ),
        DescribedTy::Generic(id, g_args) => DescribedTy::Generic(
            *id,
            g_args
                .iter()
                .map(|t| substitute_described_ty(t, args))
                .collect(),
        ),
        DescribedTy::Function {
            params,
            returns,
            throws,
        } => DescribedTy::Function {
            params: params.as_ref().map(|ps| {
                ps.iter()
                    .map(|p| substitute_described_ty(p, args))
                    .collect()
            }),
            returns: Box::new(substitute_described_ty(returns, args)),
            throws: Box::new(substitute_described_ty(throws, args)),
        },
        DescribedTy::Future(of, throws) => DescribedTy::Future(
            Box::new(substitute_described_ty(of, args)),
            Box::new(substitute_described_ty(throws, args)),
        ),
        other => other.clone(),
    }
}

fn value_matches_ty(value: &Value, ty: &DescribedTy, linked: &Linked, exact: bool) -> bool {
    match ty {
        DescribedTy::Dynamic => !exact,
        DescribedTy::Optional(inner) => {
            matches!(value, Value::Null) || value_matches_ty(value, inner, linked, exact)
        }
        DescribedTy::Union(members) => members
            .iter()
            .any(|m| value_matches_ty(value, m, linked, exact)),
        DescribedTy::Null => matches!(value, Value::Null),
        DescribedTy::Bool => matches!(value, Value::Bool(_)),
        DescribedTy::Int => matches!(value, Value::Int(_)),
        DescribedTy::Float => {
            matches!(value, Value::Float(_)) || (!exact && matches!(value, Value::Int(_)))
        }
        DescribedTy::String => matches!(value, Value::String(_)),
        DescribedTy::Bytes => matches!(value, Value::Bytes(_)),
        DescribedTy::BigInt => {
            matches!(value, Value::BigInt(_)) || (!exact && matches!(value, Value::Int(_)))
        }
        DescribedTy::Literal(lit) => match (value, lit) {
            (Value::Bool(b), Json::Bool(lb)) => b == lb,
            (Value::Int(i), Json::Number(n)) => n.as_i64() == Some(*i),
            (Value::Float(f), Json::Number(n)) => n.as_f64() == Some(*f),
            (Value::String(s), Json::String(ls)) => s == ls,
            _ => false,
        },
        DescribedTy::BigIntLiteral(s) => match value {
            Value::BigInt(b) => b.to_string() == *s,
            Value::Int(i) if !exact => i.to_string() == *s,
            _ => false,
        },
        DescribedTy::HostValue => matches!(value, Value::HostValue(_)),
        DescribedTy::List(elem) => match value {
            Value::List(items) => items
                .iter()
                .all(|v| value_matches_ty(v, elem, linked, exact)),
            Value::RefHandle { kind, .. } => *kind == super::handles::handle_kind::LIST,
            Value::Handle { .. } => !exact,
            _ => false,
        },
        DescribedTy::Map(k_ty, v_ty) => match value {
            Value::Map(entries) => entries.iter().all(|(k, v)| {
                value_matches_ty(k, k_ty, linked, exact) && value_matches_ty(v, v_ty, linked, exact)
            }),
            Value::RefHandle { kind, .. } => *kind == super::handles::handle_kind::MAP,
            Value::Handle { .. } => !exact,
            _ => false,
        },
        DescribedTy::Tuple(item_tys) => match value {
            Value::Tuple(items) => {
                items.len() == item_tys.len()
                    && items
                        .iter()
                        .zip(item_tys)
                        .all(|(v, t)| value_matches_ty(v, t, linked, exact))
            }
            Value::RefHandle { kind, .. } => *kind == super::handles::handle_kind::TUPLE,
            Value::Handle { .. } => !exact,
            _ => false,
        },
        DescribedTy::Class(id) => match value {
            Value::Instance { class, .. } | Value::Object { class, .. } => {
                linked.described(*id).is_some_and(|d| d.qualified == *class)
                    || linked
                        .described_by_name(class)
                        .is_some_and(|(cid, _)| cid == *id)
            }
            Value::RefHandle {
                kind,
                type_id,
                class,
                ..
            } => {
                *kind == super::handles::handle_kind::INSTANCE
                    && (*type_id == *id
                        || class.as_deref().is_some_and(|c| {
                            linked
                                .described_by_name(c)
                                .is_some_and(|(cid, _)| cid == *id)
                        }))
            }
            Value::Handle { .. } => !exact,
            _ => false,
        },
        DescribedTy::Generic(id, args) => match value {
            Value::Instance { class, fields } => {
                linked.described_by_name(class).is_some_and(|(cid, def)| {
                    cid == *id
                        && match &def.kind {
                            TypeKind::Class(declared) => declared.iter().all(|(fname, fty)| {
                                let sub = substitute_described_ty(fty, args);
                                match fields.iter().find(|(n, _)| n == fname) {
                                    Some((_, v)) => value_matches_ty(v, &sub, linked, exact),
                                    None => value_matches_ty(&Value::Null, &sub, linked, exact),
                                }
                            }),
                            _ => false,
                        }
                })
            }
            Value::RefHandle { kind, type_id, .. } => {
                *kind == super::handles::handle_kind::INSTANCE && *type_id == *id
            }
            Value::Handle { .. } => !exact,
            _ => false,
        },
        DescribedTy::Enum(id) => match value {
            Value::Enum { name, .. } => linked
                .described_by_name(name)
                .is_some_and(|(eid, _)| eid == *id),
            _ => false,
        },
        DescribedTy::EnumVariant(id, v_idx) => match value {
            Value::Enum { name, variant } => {
                linked.described_by_name(name).is_some_and(|(eid, def)| {
                    eid == *id
                        && match &def.kind {
                            TypeKind::Enum(variants) => {
                                variants.get(*v_idx as usize).is_some_and(|v| v == variant)
                            }
                            _ => false,
                        }
                })
            }
            _ => false,
        },
        DescribedTy::Interface(_) => matches!(
            value,
            Value::Instance { .. }
                | Value::Object { .. }
                | Value::RefHandle { .. }
                | Value::Handle { .. }
        ),
        DescribedTy::Function { .. } => matches!(
            value,
            Value::Handle { kind, .. } | Value::RefHandle { kind, .. }
                if *kind == super::handles::handle_kind::FUNCTION
        ),
        DescribedTy::Future(..) => matches!(
            value,
            Value::Handle { kind, .. } | Value::RefHandle { kind, .. }
                if *kind == super::handles::handle_kind::FUTURE
        ),
        DescribedTy::TypeParam(_) | DescribedTy::Other(_) => false,
    }
}

fn collect_list_arms<'a>(ty: &'a DescribedTy, out: &mut Vec<&'a DescribedTy>) {
    match ty {
        DescribedTy::List(elem) => out.push(elem.as_ref()),
        DescribedTy::Optional(inner) => collect_list_arms(inner, out),
        DescribedTy::Union(members) => {
            for m in members {
                collect_list_arms(m, out);
            }
        }
        _ => {}
    }
}

fn resolve_expected_list<'a>(
    expected: Option<&'a DescribedTy>,
    items: &[Value],
    linked: &Linked,
) -> Option<&'a DescribedTy> {
    let mut arms = Vec::new();
    collect_list_arms(expected?, &mut arms);
    match arms.as_slice() {
        [] => None,
        [only] => Some(*only),
        many => {
            for exact in [true, false] {
                if let Some(&elem) = many.iter().find(|&&elem| {
                    (!exact || !matches!(elem, DescribedTy::Dynamic))
                        && items
                            .iter()
                            .all(|v| value_matches_ty(v, elem, linked, exact))
                }) {
                    return Some(elem);
                }
            }
            None
        }
    }
}

fn collect_map_arms<'a>(ty: &'a DescribedTy, out: &mut Vec<(&'a DescribedTy, &'a DescribedTy)>) {
    match ty {
        DescribedTy::Map(k, v) => out.push((k.as_ref(), v.as_ref())),
        DescribedTy::Optional(inner) => collect_map_arms(inner, out),
        DescribedTy::Union(members) => {
            for m in members {
                collect_map_arms(m, out);
            }
        }
        _ => {}
    }
}

fn resolve_expected_map<'a>(
    expected: Option<&'a DescribedTy>,
    entries: &[(Value, Value)],
    linked: &Linked,
) -> Option<(&'a DescribedTy, &'a DescribedTy)> {
    let mut arms = Vec::new();
    collect_map_arms(expected?, &mut arms);
    match arms.as_slice() {
        [] => None,
        [only] => Some(*only),
        many => {
            for exact in [true, false] {
                if let Some(&(k_ty, v_ty)) = many.iter().find(|&&(k_ty, v_ty)| {
                    (!exact || !matches!(v_ty, DescribedTy::Dynamic))
                        && entries.iter().all(|(k, v)| {
                            value_matches_ty(k, k_ty, linked, exact)
                                && value_matches_ty(v, v_ty, linked, exact)
                        })
                }) {
                    return Some((k_ty, v_ty));
                }
            }
            None
        }
    }
}

fn collect_tuple_arms<'a>(ty: &'a DescribedTy, arity: usize, out: &mut Vec<&'a [DescribedTy]>) {
    match ty {
        DescribedTy::Tuple(items) if items.len() == arity => out.push(items.as_slice()),
        DescribedTy::Optional(inner) => collect_tuple_arms(inner, arity, out),
        DescribedTy::Union(members) => {
            for m in members {
                collect_tuple_arms(m, arity, out);
            }
        }
        _ => {}
    }
}

fn resolve_expected_tuple<'a>(
    expected: Option<&'a DescribedTy>,
    items: &[Value],
    linked: &Linked,
) -> Option<&'a [DescribedTy]> {
    let mut arms = Vec::new();
    collect_tuple_arms(expected?, items.len(), &mut arms);
    match arms.as_slice() {
        [] => None,
        [only] => Some(*only),
        many => {
            for exact in [true, false] {
                if let Some(&item_tys) = many.iter().find(|&&item_tys| {
                    (!exact || !item_tys.iter().all(|t| matches!(t, DescribedTy::Dynamic)))
                        && items
                            .iter()
                            .zip(item_tys)
                            .all(|(v, t)| value_matches_ty(v, t, linked, exact))
                }) {
                    return Some(item_tys);
                }
            }
            None
        }
    }
}

fn collect_generic_arms<'a>(ty: &'a DescribedTy, class_id: u32, out: &mut Vec<&'a [DescribedTy]>) {
    match ty {
        DescribedTy::Generic(id, args) if *id == class_id => out.push(args.as_slice()),
        DescribedTy::Optional(inner) => collect_generic_arms(inner, class_id, out),
        DescribedTy::Union(members) => {
            for m in members {
                collect_generic_arms(m, class_id, out);
            }
        }
        _ => {}
    }
}

fn resolve_expected_generic<'a>(
    expected: Option<&'a DescribedTy>,
    class_id: u32,
    declared: &[(String, DescribedTy)],
    fields: &[(String, Value)],
    linked: &Linked,
) -> Option<&'a [DescribedTy]> {
    let mut arms = Vec::new();
    collect_generic_arms(expected?, class_id, &mut arms);
    match arms.as_slice() {
        [] => None,
        [only] => Some(*only),
        many => {
            for exact in [true, false] {
                if let Some(&args) = many.iter().find(|&&args| {
                    (!exact || !args.iter().all(|t| matches!(t, DescribedTy::Dynamic)))
                        && declared.iter().all(|(fname, fty)| {
                            let sub = substitute_described_ty(fty, args);
                            match fields.iter().find(|(n, _)| n == fname) {
                                Some((_, v)) => value_matches_ty(v, &sub, linked, exact),
                                None => value_matches_ty(&Value::Null, &sub, linked, exact),
                            }
                        })
                }) {
                    return Some(args);
                }
            }
            None
        }
    }
}

fn encode_dynamic_typed<A: DynamicAlloc>(
    value: &Value,
    expected: Option<&DescribedTy>,
    w: &mut Writer<'_>,
    alloc: &A,
) {
    match value {
        Value::Null => w.slot_null(),
        Value::Bool(v) => w.slot_bool(*v),
        Value::Int(v) => w.slot_int(*v),
        Value::Float(v) => w.slot_float(*v),
        Value::String(s) => w.slot_string(s),
        Value::Bytes(b) => w.slot_bytes(b),
        Value::BigInt(n) => w.slot_bigint(n),
        Value::Enum { name, variant } => {
            if let Some((id, def)) = w.linked().described_by_name(name)
                && let TypeKind::Enum(variants) = &def.kind
                && let Some(idx) = variants.iter().position(|v| v == variant)
            {
                w.slot_enum(id, u32::try_from(idx).unwrap_or(0));
            } else {
                w.u8(tag::UNLISTED_ENUM);
                w.str(name);
                w.str(variant);
            }
        }
        Value::Object { handle, .. }
        | Value::Handle { handle, .. }
        | Value::RefHandle { handle, .. } => {
            w.slot_handle(handle);
        }
        Value::HostValue(v) => v.send(w),
        Value::List(items) => {
            let elem_ty = resolve_expected_list(expected, items, w.linked());
            let type_json = match elem_ty {
                Some(ty) => {
                    serde_json::json!({"kind": "list", "of": ty.to_describe_json()}).to_string()
                }
                None => r#"{"kind":"list","of":{"kind":"unknown"}}"#.to_string(),
            };
            let linked = std::sync::Arc::clone(w.linked_arc());
            let res = alloc.alloc_typed(&linked, &type_json, |iw| {
                iw.count(items.len());
                for item in items {
                    encode_dynamic_typed(item, elem_ty, iw, alloc);
                }
            });
            match res {
                Ok(h) => w.slot_handle(&h),
                Err(e) => w.refuse(e.to_string()),
            }
        }
        Value::Map(entries) => {
            let kv_ty = resolve_expected_map(expected, entries, w.linked());
            let type_json = match kv_ty {
                Some((k_ty, v_ty)) => serde_json::json!({
                    "kind": "map",
                    "key": k_ty.to_describe_json(),
                    "value": v_ty.to_describe_json(),
                })
                .to_string(),
                None => r#"{"kind":"map","key":{"kind":"string"},"value":{"kind":"unknown"}}"#
                    .to_string(),
            };
            let (k_ty, v_ty) = match kv_ty {
                Some((k, v)) => (Some(k), Some(v)),
                None => (None, None),
            };
            let linked = std::sync::Arc::clone(w.linked_arc());
            let res = alloc.alloc_typed(&linked, &type_json, |iw| {
                iw.count(entries.len());
                for (k, v) in entries {
                    encode_dynamic_typed(k, k_ty, iw, alloc);
                    encode_dynamic_typed(v, v_ty, iw, alloc);
                }
            });
            match res {
                Ok(h) => w.slot_handle(&h),
                Err(e) => w.refuse(e.to_string()),
            }
        }
        Value::Tuple(items) => {
            let item_tys = resolve_expected_tuple(expected, items, w.linked());
            let item_tys_json: Vec<Json> = match item_tys {
                Some(tys) => tys.iter().map(DescribedTy::to_describe_json).collect(),
                None => items
                    .iter()
                    .map(|_| serde_json::json!({"kind": "unknown"}))
                    .collect(),
            };
            let tj = serde_json::json!({"kind": "tuple", "items": item_tys_json}).to_string();
            let linked = std::sync::Arc::clone(w.linked_arc());
            let res = alloc.alloc_typed(&linked, &tj, |iw| {
                iw.count(items.len());
                for (i, item) in items.iter().enumerate() {
                    let exp = item_tys.and_then(|tys| tys.get(i));
                    encode_dynamic_typed(item, exp, iw, alloc);
                }
            });
            match res {
                Ok(h) => w.slot_handle(&h),
                Err(e) => w.refuse(e.to_string()),
            }
        }
        Value::Instance { class, fields } => {
            let Some((id, def)) = w.linked().described_by_name(class) else {
                w.refuse(format!("unknown class `{class}`"));
                return;
            };
            let TypeKind::Class(declared) = &def.kind else {
                w.invalid(class);
                return;
            };
            let generic_args = resolve_expected_generic(expected, id, declared, fields, w.linked())
                .map(<[DescribedTy]>::to_vec);
            let declared_fields: Vec<(String, DescribedTy)> = match &generic_args {
                Some(args) => declared
                    .iter()
                    .map(|(n, ty)| (n.clone(), substitute_described_ty(ty, args)))
                    .collect(),
                None => declared.clone(),
            };
            let linked = std::sync::Arc::clone(w.linked_arc());
            let encode_fields = |iw: &mut Writer<'_>| {
                iw.count(declared_fields.len());
                for (name, field_ty) in &declared_fields {
                    match fields.iter().find(|(n, _)| n == name) {
                        Some((_, v)) => encode_dynamic_typed(v, Some(field_ty), iw, alloc),
                        None => iw.slot_null(),
                    }
                }
            };
            let res = match generic_args {
                Some(args) => {
                    let tj = DescribedTy::Generic(id, args)
                        .to_describe_json()
                        .to_string();
                    alloc.alloc_typed(&linked, &tj, encode_fields)
                }
                None => alloc.alloc_instance(&linked, id, encode_fields),
            };
            match res {
                Ok(h) => w.slot_handle(&h),
                Err(e) => w.refuse(e.to_string()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use serde_json::json;

    use super::*;
    use crate::{
        EncodeError,
        error::HandleError,
        library::{Linked, Program},
        wire::{EncodeBuf, MAX_DEPTH, Writer},
    };

    #[derive(Debug, Clone, PartialEq)]
    enum RecordedAlloc {
        Instance {
            id: u32,
            handle_id: u64,
            body: Vec<u8>,
        },
        Typed {
            type_json: Json,
            handle_id: u64,
            body: Vec<u8>,
        },
    }

    struct RecordingAlloc {
        next_id: RefCell<u64>,
        log: RefCell<Vec<RecordedAlloc>>,
    }

    impl RecordingAlloc {
        fn new() -> Self {
            Self {
                next_id: RefCell::new(1),
                log: RefCell::new(Vec::new()),
            }
        }

        fn next_handle(&self) -> (u64, Handle) {
            let mut n = self.next_id.borrow_mut();
            let id = *n;
            *n += 1;
            (id, Handle::new(id, 0, None))
        }
    }

    impl DynamicAlloc for RecordingAlloc {
        fn alloc_instance(
            &self,
            linked: &Arc<Linked>,
            id: u32,
            encode_body: impl FnOnce(&mut Writer<'_>),
        ) -> Result<Handle, HandleError> {
            let mut buf = EncodeBuf::new();
            let mut w = Writer::new(&mut buf, linked);
            encode_body(&mut w);
            if let Err((err, sent)) = w.finish_sent() {
                sent.undo();
                return Err(HandleError::InvalidOperation {
                    message: err.to_string(),
                });
            }
            let (handle_id, handle) = self.next_handle();
            self.log.borrow_mut().push(RecordedAlloc::Instance {
                id,
                handle_id,
                body: buf.into_vec(),
            });
            Ok(handle)
        }

        fn alloc_typed(
            &self,
            linked: &Arc<Linked>,
            type_json: &str,
            encode_body: impl FnOnce(&mut Writer<'_>),
        ) -> Result<Handle, HandleError> {
            let mut buf = EncodeBuf::new();
            let mut w = Writer::new(&mut buf, linked);
            encode_body(&mut w);
            if let Err((err, sent)) = w.finish_sent() {
                sent.undo();
                return Err(HandleError::InvalidOperation {
                    message: err.to_string(),
                });
            }
            let parsed: Json = serde_json::from_str(type_json).expect("valid describe JSON");
            let (handle_id, handle) = self.next_handle();
            self.log.borrow_mut().push(RecordedAlloc::Typed {
                type_json: parsed,
                handle_id,
                body: buf.into_vec(),
            });
            Ok(handle)
        }
    }

    fn encode_dynamic_recording(
        linked: &Arc<Linked>,
        value: &Value,
    ) -> (Vec<u8>, Option<EncodeError>, Vec<RecordedAlloc>) {
        let alloc = RecordingAlloc::new();
        let mut buf = EncodeBuf::new();
        let mut w = Writer::new(&mut buf, linked);
        if value_exceeds_depth(value, w.depth()) {
            w.fail(EncodeError::TooDeep { limit: MAX_DEPTH });
        } else {
            encode_dynamic_typed(value, None, &mut w, &alloc);
        }
        let err = w.finish_sent().err().map(|(e, _)| e);
        (buf.into_vec(), err, alloc.log.into_inner())
    }

    fn alloc_summary(log: &[RecordedAlloc]) -> Vec<Json> {
        log.iter()
            .map(|rec| match rec {
                RecordedAlloc::Instance { id, .. } => json!({"instance_id": id}),
                RecordedAlloc::Typed { type_json, .. } => type_json.clone(),
            })
            .collect()
    }

    #[test]
    fn encode_dynamic_preserves_declared_field_types_for_composites() {
        let desc = json!({
            "format": 7,
            "functions": [],
            "types": [
                {
                    "id": 0, "kind": "class", "name": "C", "qualified_name": "C",
                    "fields": [
                        {"name": "items", "type": {"kind": "list", "of": {"kind": "int"}}},
                        {"name": "scores", "type": {"kind": "map", "key": {"kind": "string"}, "value": {"kind": "int"}}},
                        {"name": "pair", "type": {"kind": "tuple", "items": [{"kind": "int"}, {"kind": "string"}]}}
                    ]
                },
                {
                    "id": 1, "kind": "class", "name": "Nested", "qualified_name": "Nested",
                    "fields": [
                        {"name": "matrix", "type": {"kind": "list", "of": {"kind": "list", "of": {"kind": "int"}}}},
                        {"name": "lookup", "type": {"kind": "map", "key": {"kind": "string"}, "value": {
                            "kind": "tuple", "items": [{"kind": "int"}, {"kind": "list", "of": {"kind": "string"}}]
                        }}},
                        {"name": "children", "type": {"kind": "list", "of": {"kind": "class", "id": 0, "name": "C"}}}
                    ]
                },
                {
                    "id": 2, "kind": "class", "name": "OptHolder", "qualified_name": "OptHolder",
                    "fields": [
                        {"name": "opt_list", "type": {"kind": "optional", "of": {"kind": "list", "of": {"kind": "int"}}}},
                        {"name": "opt_map", "type": {"kind": "optional", "of": {"kind": "map", "key": {"kind": "string"}, "value": {"kind": "int"}}}},
                        {"name": "opt_tuple", "type": {"kind": "optional", "of": {"kind": "tuple", "items": [{"kind": "int"}, {"kind": "string"}]}}},
                        {"name": "list_of_opt_list", "type": {"kind": "list", "of": {"kind": "optional", "of": {"kind": "list", "of": {"kind": "int"}}}}}
                    ]
                },
                {
                    "id": 3, "kind": "class", "name": "UnionHolder", "qualified_name": "UnionHolder",
                    "fields": [
                        {"name": "list_or_str", "type": {"kind": "union", "members": [{"kind": "list", "of": {"kind": "int"}}, {"kind": "string"}]}},
                        {"name": "list_or_null", "type": {"kind": "union", "members": [{"kind": "list", "of": {"kind": "int"}}, {"kind": "null"}]}},
                        {"name": "int_or_str_list", "type": {"kind": "union", "members": [{"kind": "list", "of": {"kind": "int"}}, {"kind": "list", "of": {"kind": "string"}}]}},
                        {"name": "float_or_int_list", "type": {"kind": "union", "members": [{"kind": "list", "of": {"kind": "float"}}, {"kind": "list", "of": {"kind": "int"}}]}},
                        {"name": "map_union", "type": {"kind": "union", "members": [
                            {"kind": "map", "key": {"kind": "string"}, "value": {"kind": "int"}},
                            {"kind": "map", "key": {"kind": "string"}, "value": {"kind": "string"}}
                        ]}},
                        {"name": "tuple_union", "type": {"kind": "union", "members": [
                            {"kind": "tuple", "items": [{"kind": "int"}, {"kind": "string"}]},
                            {"kind": "tuple", "items": [{"kind": "int"}, {"kind": "string"}, {"kind": "bool"}]}
                        ]}}
                    ]
                },
                {
                    "id": 4, "kind": "class", "name": "Box", "qualified_name": "Box",
                    "fields": [
                        {"name": "items", "type": {"kind": "list", "of": {"kind": "erased", "type_param": 0}}}
                    ]
                },
                {
                    "id": 5, "kind": "class", "name": "GenericHolder", "qualified_name": "GenericHolder",
                    "fields": [
                        {"name": "boxed", "type": {"kind": "class", "id": 4, "name": "Box", "args": [{"kind": "int"}]}},
                        {"name": "opt_boxed", "type": {"kind": "optional", "of": {"kind": "class", "id": 4, "name": "Box", "args": [{"kind": "string"}]}}},
                        {"name": "union_boxed", "type": {"kind": "union", "members": [
                            {"kind": "class", "id": 4, "name": "Box", "args": [{"kind": "int"}]},
                            {"kind": "class", "id": 4, "name": "Box", "args": [{"kind": "string"}]}
                        ]}}
                    ]
                },
                {
                    "id": 6, "kind": "enum", "name": "Color", "qualified_name": "Color",
                    "variants": ["Red", "Green"]
                },
                {
                    "id": 7, "kind": "interface", "name": "Animal", "qualified_name": "Animal"
                },
                {
                    "id": 8, "kind": "class", "name": "SpecialContainers", "qualified_name": "SpecialContainers",
                    "fields": [
                        {"name": "by_color", "type": {"kind": "map", "key": {"kind": "enum", "id": 6, "name": "Color"}, "value": {"kind": "list", "of": {"kind": "int"}}}},
                        {"name": "reds", "type": {"kind": "list", "of": {"kind": "enum", "id": 6, "name": "Color", "variant": 0}}},
                        {"name": "pets", "type": {"kind": "list", "of": {"kind": "interface", "id": 7, "name": "Animal"}}}
                    ]
                }
            ]
        });
        let program: &'static Program = Box::leak(Box::new(Program {
            functions: &[],
            types: &[],
        }));
        let linked = Arc::new(Linked::new(program, &desc, None));

        // 1. Direct list, map, and tuple fields on a class instance.
        let c_val = Value::Instance {
            class: "C".to_string(),
            fields: vec![
                (
                    "items".to_string(),
                    Value::List(vec![Value::Int(1), Value::Int(2)]),
                ),
                (
                    "scores".to_string(),
                    Value::Map(vec![(Value::String("a".to_string()), Value::Int(10))]),
                ),
                (
                    "pair".to_string(),
                    Value::Tuple(vec![Value::Int(7), Value::String("ok".to_string())]),
                ),
            ],
        };
        let (_, err, log) = encode_dynamic_recording(&linked, &c_val);
        assert_eq!(err, None);
        assert_eq!(
            alloc_summary(&log),
            vec![
                json!({"kind": "list", "of": {"kind": "int"}}),
                json!({"kind": "map", "key": {"kind": "string"}, "value": {"kind": "int"}}),
                json!({"kind": "tuple", "items": [{"kind": "int"}, {"kind": "string"}]}),
                json!({"instance_id": 0}),
            ]
        );

        // 2. Nested composites: int[][], map<string, (int, string[])>, C[].
        let nested_val = Value::Instance {
            class: "Nested".to_string(),
            fields: vec![
                (
                    "matrix".to_string(),
                    Value::List(vec![Value::List(vec![Value::Int(1)])]),
                ),
                (
                    "lookup".to_string(),
                    Value::Map(vec![(
                        Value::String("k".to_string()),
                        Value::Tuple(vec![
                            Value::Int(3),
                            Value::List(vec![Value::String("tag".to_string())]),
                        ]),
                    )]),
                ),
                ("children".to_string(), Value::List(vec![c_val])),
            ],
        };
        let (_, err, log) = encode_dynamic_recording(&linked, &nested_val);
        assert_eq!(err, None);
        assert_eq!(
            alloc_summary(&log),
            vec![
                // matrix: inner int[], then outer int[][]
                json!({"kind": "list", "of": {"kind": "int"}}),
                json!({"kind": "list", "of": {"kind": "list", "of": {"kind": "int"}}}),
                // lookup: inner string[], then (int, string[]), then map<string, (int, string[])>
                json!({"kind": "list", "of": {"kind": "string"}}),
                json!({"kind": "tuple", "items": [{"kind": "int"}, {"kind": "list", "of": {"kind": "string"}}]}),
                json!({"kind": "map", "key": {"kind": "string"}, "value": {
                    "kind": "tuple", "items": [{"kind": "int"}, {"kind": "list", "of": {"kind": "string"}}]
                }}),
                // children: C's own composite fields, then C instance, then list<C>
                json!({"kind": "list", "of": {"kind": "int"}}),
                json!({"kind": "map", "key": {"kind": "string"}, "value": {"kind": "int"}}),
                json!({"kind": "tuple", "items": [{"kind": "int"}, {"kind": "string"}]}),
                json!({"instance_id": 0}),
                json!({"kind": "list", "of": {"kind": "class", "id": 0}}),
                // Nested instance
                json!({"instance_id": 1}),
            ]
        );

        // 3. Optional composites (non-null, empty list, and null elements inside (int[]?)[]).
        let opt_present = Value::Instance {
            class: "OptHolder".to_string(),
            fields: vec![
                ("opt_list".to_string(), Value::List(vec![])),
                (
                    "opt_map".to_string(),
                    Value::Map(vec![(Value::String("x".to_string()), Value::Int(5))]),
                ),
                (
                    "opt_tuple".to_string(),
                    Value::Tuple(vec![Value::Int(1), Value::String("y".to_string())]),
                ),
                (
                    "list_of_opt_list".to_string(),
                    Value::List(vec![Value::Null, Value::List(vec![Value::Int(9)])]),
                ),
            ],
        };
        let (_, err, log) = encode_dynamic_recording(&linked, &opt_present);
        assert_eq!(err, None);
        assert_eq!(
            alloc_summary(&log),
            vec![
                json!({"kind": "list", "of": {"kind": "int"}}),
                json!({"kind": "map", "key": {"kind": "string"}, "value": {"kind": "int"}}),
                json!({"kind": "tuple", "items": [{"kind": "int"}, {"kind": "string"}]}),
                json!({"kind": "list", "of": {"kind": "int"}}),
                json!({"kind": "list", "of": {"kind": "optional", "of": {"kind": "list", "of": {"kind": "int"}}}}),
                json!({"instance_id": 2}),
            ]
        );

        let opt_nulls = Value::Instance {
            class: "OptHolder".to_string(),
            fields: vec![
                ("opt_list".to_string(), Value::Null),
                ("opt_map".to_string(), Value::Null),
                ("opt_tuple".to_string(), Value::Null),
                (
                    "list_of_opt_list".to_string(),
                    Value::List(vec![Value::Null]),
                ),
            ],
        };
        let (_, err, log) = encode_dynamic_recording(&linked, &opt_nulls);
        assert_eq!(err, None);
        assert_eq!(
            alloc_summary(&log),
            vec![
                json!({"kind": "list", "of": {"kind": "optional", "of": {"kind": "list", "of": {"kind": "int"}}}}),
                json!({"instance_id": 2}),
            ]
        );

        // 4. Union composites: single-arm, null-union, multi-arm disambiguation, exact int vs float.
        let union_val = Value::Instance {
            class: "UnionHolder".to_string(),
            fields: vec![
                ("list_or_str".to_string(), Value::List(vec![Value::Int(1)])),
                ("list_or_null".to_string(), Value::List(vec![])),
                (
                    "int_or_str_list".to_string(),
                    Value::List(vec![Value::String("hi".to_string())]),
                ),
                (
                    "float_or_int_list".to_string(),
                    Value::List(vec![Value::Int(42)]),
                ),
                (
                    "map_union".to_string(),
                    Value::Map(vec![(
                        Value::String("k".to_string()),
                        Value::String("v".to_string()),
                    )]),
                ),
                (
                    "tuple_union".to_string(),
                    Value::Tuple(vec![
                        Value::Int(1),
                        Value::String("two".to_string()),
                        Value::Bool(true),
                    ]),
                ),
            ],
        };
        let (_, err, log) = encode_dynamic_recording(&linked, &union_val);
        assert_eq!(err, None);
        assert_eq!(
            alloc_summary(&log),
            vec![
                json!({"kind": "list", "of": {"kind": "int"}}),
                json!({"kind": "list", "of": {"kind": "int"}}),
                json!({"kind": "list", "of": {"kind": "string"}}),
                json!({"kind": "list", "of": {"kind": "int"}}),
                json!({"kind": "map", "key": {"kind": "string"}, "value": {"kind": "string"}}),
                json!({"kind": "tuple", "items": [{"kind": "int"}, {"kind": "string"}, {"kind": "bool"}]}),
                json!({"instance_id": 3}),
            ]
        );

        // 5. Generic class instances (direct, optional, and union) substitute type params.
        let generic_val = Value::Instance {
            class: "GenericHolder".to_string(),
            fields: vec![
                (
                    "boxed".to_string(),
                    Value::Instance {
                        class: "Box".to_string(),
                        fields: vec![("items".to_string(), Value::List(vec![Value::Int(1)]))],
                    },
                ),
                (
                    "opt_boxed".to_string(),
                    Value::Instance {
                        class: "Box".to_string(),
                        fields: vec![(
                            "items".to_string(),
                            Value::List(vec![Value::String("a".to_string())]),
                        )],
                    },
                ),
                (
                    "union_boxed".to_string(),
                    Value::Instance {
                        class: "Box".to_string(),
                        fields: vec![(
                            "items".to_string(),
                            Value::List(vec![Value::String("b".to_string())]),
                        )],
                    },
                ),
            ],
        };
        let (_, err, log) = encode_dynamic_recording(&linked, &generic_val);
        assert_eq!(err, None);
        assert_eq!(
            alloc_summary(&log),
            vec![
                json!({"kind": "list", "of": {"kind": "int"}}),
                json!({"kind": "class", "id": 4, "args": [{"kind": "int"}]}),
                json!({"kind": "list", "of": {"kind": "string"}}),
                json!({"kind": "class", "id": 4, "args": [{"kind": "string"}]}),
                json!({"kind": "list", "of": {"kind": "string"}}),
                json!({"kind": "class", "id": 4, "args": [{"kind": "string"}]}),
                json!({"instance_id": 5}),
            ]
        );

        // 6. Special container element/key types: enum map key, enum variant list, interface list.
        let special_val = Value::Instance {
            class: "SpecialContainers".to_string(),
            fields: vec![
                (
                    "by_color".to_string(),
                    Value::Map(vec![(
                        Value::Enum {
                            name: "Color".to_string(),
                            variant: "Red".to_string(),
                        },
                        Value::List(vec![Value::Int(3)]),
                    )]),
                ),
                (
                    "reds".to_string(),
                    Value::List(vec![Value::Enum {
                        name: "Color".to_string(),
                        variant: "Red".to_string(),
                    }]),
                ),
                ("pets".to_string(), Value::List(vec![])),
            ],
        };
        let (_, err, log) = encode_dynamic_recording(&linked, &special_val);
        assert_eq!(err, None);
        assert_eq!(
            alloc_summary(&log),
            vec![
                json!({"kind": "list", "of": {"kind": "int"}}),
                json!({"kind": "map", "key": {"kind": "enum", "id": 6}, "value": {"kind": "list", "of": {"kind": "int"}}}),
                json!({"kind": "list", "of": {"kind": "enum", "id": 6, "variant": 0}}),
                json!({"kind": "list", "of": {"kind": "interface", "id": 7}}),
                json!({"instance_id": 8}),
            ]
        );

        // 7. Top-level untyped containers continue falling back to `unknown`.
        let (_, err, log) = encode_dynamic_recording(&linked, &Value::List(vec![Value::Int(1)]));
        assert_eq!(err, None);
        assert_eq!(
            alloc_summary(&log),
            vec![json!({"kind": "list", "of": {"kind": "unknown"}})]
        );
    }
}
