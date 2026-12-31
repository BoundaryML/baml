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
            "enum" => Self::Enum(id()),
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
            "unknown" | "interface" => Self::Dynamic,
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
    encode_dynamic_checked(value, w);
}

fn encode_dynamic_checked(value: &Value, w: &mut Writer<'_>) {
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
            let linked = std::sync::Arc::clone(w.linked_arc());
            let res = super::handles::ObjectHandle::alloc_typed(
                &linked,
                r#"{"kind":"list","of":{"kind":"unknown"}}"#,
                |iw| {
                    iw.count(items.len());
                    for item in items {
                        encode_dynamic_checked(item, iw);
                    }
                },
            );
            match res {
                Ok(h) => w.slot_handle(h.handle()),
                Err(e) => w.refuse(e.to_string()),
            }
        }
        Value::Map(entries) => {
            let linked = std::sync::Arc::clone(w.linked_arc());
            let res = super::handles::ObjectHandle::alloc_typed(
                &linked,
                r#"{"kind":"map","key":{"kind":"string"},"value":{"kind":"unknown"}}"#,
                |iw| {
                    iw.count(entries.len());
                    for (k, v) in entries {
                        encode_dynamic_checked(k, iw);
                        encode_dynamic_checked(v, iw);
                    }
                },
            );
            match res {
                Ok(h) => w.slot_handle(h.handle()),
                Err(e) => w.refuse(e.to_string()),
            }
        }
        Value::Tuple(items) => {
            let item_tys: Vec<Json> = items
                .iter()
                .map(|_| serde_json::json!({"kind": "unknown"}))
                .collect();
            let tj = serde_json::json!({"kind": "tuple", "items": item_tys}).to_string();
            let linked = std::sync::Arc::clone(w.linked_arc());
            let res = super::handles::ObjectHandle::alloc_typed(&linked, &tj, |iw| {
                iw.count(items.len());
                for item in items {
                    encode_dynamic_checked(item, iw);
                }
            });
            match res {
                Ok(h) => w.slot_handle(h.handle()),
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
            let declared_names: Vec<String> = declared.iter().map(|(n, _)| n.clone()).collect();
            let linked = std::sync::Arc::clone(w.linked_arc());
            let res = super::handles::ObjectHandle::alloc(&linked, id, |iw| {
                iw.count(declared_names.len());
                for name in &declared_names {
                    match fields.iter().find(|(n, _)| n == name) {
                        Some((_, v)) => encode_dynamic_checked(v, iw),
                        None => iw.slot_null(),
                    }
                }
            });
            match res {
                Ok(h) => w.slot_handle(h.handle()),
                Err(e) => w.refuse(e.to_string()),
            }
        }
    }
}
