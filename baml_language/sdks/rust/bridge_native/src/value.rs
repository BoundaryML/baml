//! Values whose type is not known statically: BAML `unknown`, thrown values,
//! and panics.
//!
//! Format v7 wire values are flat self-describing slots (`tag::*`): scalars,
//! enums, host values, and `REF_HANDLE`s for heap objects (`instance`, `list`,
//! `map`, `tuple`, `string`, `bytes`, `bigint`, `function`, `future`, `object`).
//! Panics cross as flat `PANIC_RECORD` (or `STRING` / scalar) slots without
//! issuing heap handles.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use num_bigint::BigInt;
use serde_json::Value as Json;

use super::{
    error::DecodeError,
    function::Handle,
    host::HostValue,
    library::{Linked, TypeDef, TypeKind},
    realized_ty::{Freshness, FunctionParamMode, FunctionParamTy, Literal, RealizedTy, WireHead},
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
    /// An interface type (`Animal`, `Container<int>`), preserving its `describe` id,
    /// generic type arguments, and associated-type bindings.
    Interface(u32, Vec<DescribedTy>, Vec<(String, DescribedTy)>),
    Optional(Box<DescribedTy>),
    List(Box<DescribedTy>),
    Map(Box<DescribedTy>, Box<DescribedTy>),
    Tuple(Vec<DescribedTy>),
    Union(Vec<DescribedTy>),
    /// An unrolled type alias carrying its qualified name (from `"alias"` on
    /// the unrolled body in `describe` JSON).
    Alias {
        qualified_name: String,
        body: Box<DescribedTy>,
    },
    /// A recursive self-reference to an enclosing type alias
    /// (`{"kind": "unknown", "alias": qn}` or `{"kind": "alias", "qualified_name": qn}`).
    RecursiveAlias(String),
    /// `unknown` and interfaces.
    Dynamic,
    /// Anything else.
    Other(String),
}

impl DescribedTy {
    pub(crate) fn parse(ty: &Json) -> Self {
        let kind = ty["kind"].as_str().unwrap_or("");
        let alias = ty.get("alias").and_then(Json::as_str);
        if kind == "unknown" {
            return match alias {
                Some(qn) => Self::RecursiveAlias(qn.to_string()),
                None => Self::Dynamic,
            };
        }
        if kind == "alias" {
            return match ty.get("qualified_name").and_then(Json::as_str).or(alias) {
                Some(qn) => Self::RecursiveAlias(qn.to_string()),
                None => Self::Other("alias".to_string()),
            };
        }
        let id = || u32::try_from(ty["id"].as_u64().unwrap_or(u64::MAX)).unwrap_or(u32::MAX);
        let parsed = match kind {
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
                Some(iface_id) => {
                    let args = ty["args"]
                        .as_array()
                        .map(|items| items.iter().map(Self::parse).collect())
                        .unwrap_or_default();
                    let assoc = ty["associated_types"]
                        .as_array()
                        .map(|items| {
                            items
                                .iter()
                                .filter_map(|pair| {
                                    let arr = pair.as_array()?;
                                    if arr.len() == 2 {
                                        Some((arr[0].as_str()?.to_string(), Self::parse(&arr[1])))
                                    } else {
                                        None
                                    }
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    Self::Interface(iface_id, args, assoc)
                }
                None => Self::Dynamic,
            },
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
        };
        match alias {
            Some(qn) => Self::Alias {
                qualified_name: qn.to_string(),
                body: Box::new(parsed),
            },
            None => parsed,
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
            Self::Interface(id, args, assoc) => {
                let mut obj = serde_json::json!({"kind": "interface", "id": id});
                if !args.is_empty() {
                    obj["args"] =
                        serde_json::Value::Array(args.iter().map(Self::to_describe_json).collect());
                }
                if !assoc.is_empty() {
                    obj["associated_types"] = serde_json::Value::Array(
                        assoc
                            .iter()
                            .map(|(k, v)| serde_json::json!([k, v.to_describe_json()]))
                            .collect(),
                    );
                }
                obj
            }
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
            Self::Alias { qualified_name, .. } | Self::RecursiveAlias(qualified_name) => {
                serde_json::json!({"kind": "alias", "qualified_name": qualified_name})
            }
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
    let aliases = HashMap::new();
    encode_dynamic_typed(value, None, &aliases, w, &RealAlloc);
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
        DescribedTy::Alias {
            qualified_name,
            body,
        } => DescribedTy::Alias {
            qualified_name: qualified_name.clone(),
            body: Box::new(substitute_described_ty(body, args)),
        },
        other => other.clone(),
    }
}

fn contains_alias(ty: &DescribedTy) -> bool {
    match ty {
        DescribedTy::Alias { .. } => true,
        DescribedTy::Optional(inner) | DescribedTy::List(inner) => contains_alias(inner),
        DescribedTy::Map(k, v) | DescribedTy::Future(k, v) => {
            contains_alias(k) || contains_alias(v)
        }
        DescribedTy::Tuple(items) | DescribedTy::Union(items) | DescribedTy::Generic(_, items) => {
            items.iter().any(contains_alias)
        }
        DescribedTy::Function {
            params,
            returns,
            throws,
        } => {
            params
                .as_deref()
                .is_some_and(|ps| ps.iter().any(contains_alias))
                || contains_alias(returns)
                || contains_alias(throws)
        }
        _ => false,
    }
}

fn collect_alias_defs<'a>(ty: &'a DescribedTy, out: &mut HashMap<&'a str, &'a DescribedTy>) {
    match ty {
        DescribedTy::Alias {
            qualified_name,
            body,
        } => {
            out.entry(qualified_name.as_str()).or_insert(body.as_ref());
            collect_alias_defs(body, out);
        }
        DescribedTy::Optional(inner) | DescribedTy::List(inner) => {
            collect_alias_defs(inner, out);
        }
        DescribedTy::Map(k, v) | DescribedTy::Future(k, v) => {
            collect_alias_defs(k, out);
            collect_alias_defs(v, out);
        }
        DescribedTy::Tuple(items) | DescribedTy::Union(items) | DescribedTy::Generic(_, items) => {
            for item in items {
                collect_alias_defs(item, out);
            }
        }
        DescribedTy::Function {
            params,
            returns,
            throws,
        } => {
            for p in params.iter().flatten() {
                collect_alias_defs(p, out);
            }
            collect_alias_defs(returns, out);
            collect_alias_defs(throws, out);
        }
        _ => {}
    }
}

fn with_alias_defs<'a, R>(
    ty: &'a DescribedTy,
    aliases: &HashMap<&'a str, &'a DescribedTy>,
    f: impl FnOnce(&HashMap<&'a str, &'a DescribedTy>) -> R,
) -> R {
    if contains_alias(ty) {
        let mut extended = aliases.clone();
        collect_alias_defs(ty, &mut extended);
        f(&extended)
    } else {
        f(aliases)
    }
}

fn is_unresolved_dynamic(ty: &DescribedTy, aliases: &HashMap<&str, &DescribedTy>) -> bool {
    match ty {
        DescribedTy::Dynamic => true,
        DescribedTy::RecursiveAlias(qn) => !aliases.contains_key(qn.as_str()),
        _ => false,
    }
}

fn wire_head_for_id(linked: &Linked, id: u32) -> WireHead {
    match linked.described(id) {
        Some(def) => WireHead::new(0, Some(id), def.qualified.clone()),
        None => WireHead::new(0, Some(id), String::new()),
    }
}

fn described_to_realized(ty: &DescribedTy, linked: &Linked) -> Option<RealizedTy> {
    Some(match ty {
        DescribedTy::Int => RealizedTy::Int,
        DescribedTy::Float => RealizedTy::Float,
        DescribedTy::Bool => RealizedTy::Bool,
        DescribedTy::Null => RealizedTy::Null,
        DescribedTy::String => RealizedTy::String,
        DescribedTy::Bytes => RealizedTy::Uint8Array,
        DescribedTy::BigInt => RealizedTy::Bigint,
        DescribedTy::Literal(v) => {
            let lit = match v {
                Json::Bool(b) => Literal::Bool(*b),
                Json::String(s) => Literal::String(s.clone()),
                Json::Number(n) => {
                    if let Some(i) = n.as_i64() {
                        Literal::Int(i)
                    } else {
                        Literal::Float(n.to_string())
                    }
                }
                _ => return None,
            };
            RealizedTy::Literal(lit, Freshness::Regular)
        }
        DescribedTy::BigIntLiteral(s) => {
            RealizedTy::Literal(Literal::Bigint(s.parse().ok()?), Freshness::Regular)
        }
        DescribedTy::HostValue => {
            RealizedTy::Class(linked.wire_head_by_name("baml.host.Value"), Box::new([]))
        }
        DescribedTy::Class(id) => RealizedTy::Class(wire_head_for_id(linked, *id), Box::new([])),
        DescribedTy::Generic(id, args) => RealizedTy::Class(
            wire_head_for_id(linked, *id),
            args.iter()
                .map(|a| described_to_realized(a, linked))
                .collect::<Option<Vec<_>>>()?
                .into_boxed_slice(),
        ),
        DescribedTy::Enum(id) => RealizedTy::Enum(wire_head_for_id(linked, *id)),
        DescribedTy::EnumVariant(id, v_idx) => {
            let def = linked.described(*id)?;
            let TypeKind::Enum(variants) = &def.kind else {
                return None;
            };
            let variant = variants.get(*v_idx as usize)?.clone();
            RealizedTy::EnumVariant(wire_head_for_id(linked, *id), variant)
        }
        DescribedTy::Interface(id, args, assoc) => RealizedTy::Interface(
            wire_head_for_id(linked, *id),
            args.iter()
                .map(|a| described_to_realized(a, linked))
                .collect::<Option<Vec<_>>>()?
                .into_boxed_slice(),
            assoc
                .iter()
                .map(|(k, v)| Some((k.clone(), described_to_realized(v, linked)?)))
                .collect::<Option<Vec<_>>>()?
                .into_boxed_slice(),
        ),
        DescribedTy::Optional(inner) => RealizedTy::Union(Box::new([
            described_to_realized(inner, linked)?,
            RealizedTy::Null,
        ]))
        .canonicalize(),
        DescribedTy::List(elem) => RealizedTy::List(Box::new(described_to_realized(elem, linked)?)),
        DescribedTy::Map(k, v) => RealizedTy::Map {
            key: Box::new(described_to_realized(k, linked)?),
            value: Box::new(described_to_realized(v, linked)?),
        },
        DescribedTy::Tuple(items) => RealizedTy::Tuple(
            items
                .iter()
                .map(|t| described_to_realized(t, linked))
                .collect::<Option<Vec<_>>>()?
                .into_boxed_slice(),
        ),
        DescribedTy::Union(members) => RealizedTy::Union(
            members
                .iter()
                .map(|m| described_to_realized(m, linked))
                .collect::<Option<Vec<_>>>()?
                .into_boxed_slice(),
        )
        .canonicalize(),
        DescribedTy::Function {
            params: Some(params),
            returns,
            throws,
        } => RealizedTy::Function {
            params: params
                .iter()
                .map(|p| {
                    Some(FunctionParamTy::required(
                        None,
                        described_to_realized(p, linked)?,
                    ))
                })
                .collect::<Option<Vec<_>>>()?
                .into_boxed_slice(),
            ret: Box::new(described_to_realized(returns, linked)?),
            throws: Box::new(described_to_realized(throws, linked)?),
        },
        DescribedTy::Function { params: None, .. } => return None,
        DescribedTy::Future(of, throws) => RealizedTy::Future(
            Box::new(described_to_realized(of, linked)?),
            Box::new(described_to_realized(throws, linked)?),
        ),
        DescribedTy::Alias { qualified_name, .. } | DescribedTy::RecursiveAlias(qualified_name) => {
            RealizedTy::TypeAlias(WireHead::new(0, None, qualified_name.clone()))
        }
        DescribedTy::Dynamic => RealizedTy::Unknown,
        DescribedTy::Other(kind) if kind == "never" => RealizedTy::Never,
        DescribedTy::Other(kind) if kind == "type" => RealizedTy::Type,
        DescribedTy::TypeParam(_) | DescribedTy::Other(_) => return None,
    })
}

fn realized_ty_matches_described_invariant(
    actual: &RealizedTy,
    expected: &DescribedTy,
    linked: &Linked,
) -> bool {
    match expected {
        DescribedTy::List(elem) => matches!(
            actual,
            RealizedTy::List(actual_elem)
                if realized_ty_matches_described_invariant(actual_elem, elem, linked)
        ),
        DescribedTy::Map(k, v) => matches!(
            actual,
            RealizedTy::Map { key, value }
                if realized_ty_matches_described_invariant(key, k, linked)
                    && realized_ty_matches_described_invariant(value, v, linked)
        ),
        DescribedTy::Tuple(items) => matches!(
            actual,
            RealizedTy::Tuple(actual_items)
                if actual_items.len() == items.len()
                    && actual_items
                        .iter()
                        .zip(items)
                        .all(|(a, e)| realized_ty_matches_described_invariant(a, e, linked))
        ),
        DescribedTy::Class(id) => {
            let is_opaque = linked
                .described(*id)
                .is_some_and(|d| matches!(d.kind, TypeKind::Opaque));
            let expected_head = wire_head_for_id(linked, *id);
            matches!(
                actual,
                RealizedTy::Class(head, args)
                    if head.matches(&expected_head) && (is_opaque || args.is_empty())
            )
        }
        DescribedTy::Generic(id, args) => {
            let expected_head = wire_head_for_id(linked, *id);
            matches!(
                actual,
                RealizedTy::Class(head, actual_args)
                    if head.matches(&expected_head)
                        && actual_args.len() == args.len()
                        && actual_args
                            .iter()
                            .zip(args)
                            .all(|(a, e)| realized_ty_matches_described_invariant(a, e, linked))
            )
        }
        DescribedTy::Function {
            params,
            returns,
            throws,
        } => {
            realized_fn_matches_described(actual, params.as_deref(), returns, throws, linked, true)
        }
        DescribedTy::Future(of, throws) => {
            realized_future_matches_described(actual, of, throws, linked, true)
        }
        DescribedTy::Alias { qualified_name, .. } | DescribedTy::RecursiveAlias(qualified_name) => {
            let expected_head = WireHead::new(0, None, qualified_name.clone());
            matches!(actual, RealizedTy::TypeAlias(head) if head.matches(&expected_head))
        }
        other => described_to_realized(other, linked).is_some_and(|exp| actual.exact_eq(&exp)),
    }
}

fn throws_matches_described(
    actual_throws: &RealizedTy,
    expected_throws: &DescribedTy,
    linked: &Linked,
    exact: bool,
) -> bool {
    if realized_ty_matches_described_invariant(actual_throws, expected_throws, linked) {
        return true;
    }
    if !exact {
        return matches!(actual_throws, RealizedTy::Never)
            || matches!(expected_throws, DescribedTy::Dynamic);
    }
    false
}

fn realized_fn_matches_described(
    actual: &RealizedTy,
    expected_params: Option<&[DescribedTy]>,
    expected_returns: &DescribedTy,
    expected_throws: &DescribedTy,
    linked: &Linked,
    exact: bool,
) -> bool {
    let RealizedTy::Function {
        params: actual_params,
        ret: actual_ret,
        throws: actual_throws,
    } = actual
    else {
        return false;
    };
    let Some(exp_params) = expected_params else {
        return true;
    };
    actual_params.len() == exp_params.len()
        && actual_params
            .iter()
            .zip(exp_params)
            .all(|(a, e)| realized_ty_matches_described_invariant(&a.ty, e, linked))
        && realized_ty_matches_described_invariant(actual_ret, expected_returns, linked)
        && throws_matches_described(actual_throws, expected_throws, linked, exact)
}

fn realized_future_matches_described(
    actual: &RealizedTy,
    expected_of: &DescribedTy,
    expected_throws: &DescribedTy,
    linked: &Linked,
    exact: bool,
) -> bool {
    let RealizedTy::Future(actual_of, actual_throws) = actual else {
        return false;
    };
    realized_ty_matches_described_invariant(actual_of, expected_of, linked)
        && throws_matches_described(actual_throws, expected_throws, linked, exact)
}

type MatchMemo = HashMap<(usize, usize, bool), bool>;

fn value_matches_ty<'a>(
    value: &Value,
    ty: &'a DescribedTy,
    linked: &Linked,
    aliases: &HashMap<&'a str, &'a DescribedTy>,
    visiting: &mut HashSet<&'a str>,
    exact: bool,
) -> bool {
    let mut memo = MatchMemo::new();
    let mut hit_cycle = false;
    value_matches_ty_memo(
        value,
        ty,
        linked,
        aliases,
        visiting,
        exact,
        &mut memo,
        &mut hit_cycle,
    )
}

#[allow(clippy::too_many_arguments)]
fn value_matches_ty_memo<'a>(
    value: &Value,
    ty: &'a DescribedTy,
    linked: &Linked,
    aliases: &HashMap<&'a str, &'a DescribedTy>,
    visiting: &mut HashSet<&'a str>,
    exact: bool,
    memo: &mut MatchMemo,
    hit_cycle: &mut bool,
) -> bool {
    let key = (
        std::ptr::from_ref(value) as usize,
        std::ptr::from_ref(ty) as usize,
        exact,
    );
    if let Some(&cached) = memo.get(&key) {
        return cached;
    }
    let visiting_empty = visiting.is_empty();
    let mut local_hit_cycle = false;
    let matched = match ty {
        DescribedTy::Dynamic => !exact,
        DescribedTy::Alias {
            qualified_name,
            body,
        } => {
            if !visiting.insert(qualified_name.as_str()) {
                local_hit_cycle = true;
                false
            } else {
                let matched = value_matches_ty_memo(
                    value,
                    body,
                    linked,
                    aliases,
                    visiting,
                    exact,
                    memo,
                    &mut local_hit_cycle,
                );
                visiting.remove(qualified_name.as_str());
                matched
            }
        }
        DescribedTy::RecursiveAlias(qn) => match aliases.get(qn.as_str()) {
            Some(&body) => {
                if !visiting.insert(qn.as_str()) {
                    local_hit_cycle = true;
                    false
                } else {
                    let matched = value_matches_ty_memo(
                        value,
                        body,
                        linked,
                        aliases,
                        visiting,
                        exact,
                        memo,
                        &mut local_hit_cycle,
                    );
                    visiting.remove(qn.as_str());
                    matched
                }
            }
            None => !exact,
        },
        DescribedTy::Optional(inner) => {
            matches!(value, Value::Null)
                || value_matches_ty_memo(
                    value,
                    inner,
                    linked,
                    aliases,
                    visiting,
                    exact,
                    memo,
                    &mut local_hit_cycle,
                )
        }
        DescribedTy::Union(members) => members.iter().any(|m| {
            value_matches_ty_memo(
                value,
                m,
                linked,
                aliases,
                visiting,
                exact,
                memo,
                &mut local_hit_cycle,
            )
        }),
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
            Value::List(items) => items.iter().all(|v| {
                let mut child_hit_cycle = false;
                value_matches_ty_memo(
                    v,
                    elem,
                    linked,
                    aliases,
                    &mut HashSet::new(),
                    exact,
                    memo,
                    &mut child_hit_cycle,
                )
            }),
            Value::RefHandle {
                kind, realized_ty, ..
            } => {
                *kind == super::handles::handle_kind::LIST
                    && match realized_ty.as_deref() {
                        Some(actual) => realized_ty_matches_described_invariant(actual, ty, linked),
                        None => true,
                    }
            }
            Value::Handle { .. } => !exact,
            _ => false,
        },
        DescribedTy::Map(k_ty, v_ty) => match value {
            Value::Map(entries) => entries.iter().all(|(k, v)| {
                let mut key_hit_cycle = false;
                let mut val_hit_cycle = false;
                value_matches_ty_memo(
                    k,
                    k_ty,
                    linked,
                    aliases,
                    &mut HashSet::new(),
                    exact,
                    memo,
                    &mut key_hit_cycle,
                ) && value_matches_ty_memo(
                    v,
                    v_ty,
                    linked,
                    aliases,
                    &mut HashSet::new(),
                    exact,
                    memo,
                    &mut val_hit_cycle,
                )
            }),
            Value::RefHandle {
                kind, realized_ty, ..
            } => {
                *kind == super::handles::handle_kind::MAP
                    && match realized_ty.as_deref() {
                        Some(actual) => realized_ty_matches_described_invariant(actual, ty, linked),
                        None => true,
                    }
            }
            Value::Handle { .. } => !exact,
            _ => false,
        },
        DescribedTy::Tuple(item_tys) => match value {
            Value::Tuple(items) => {
                items.len() == item_tys.len()
                    && items.iter().zip(item_tys).all(|(v, t)| {
                        let mut child_hit_cycle = false;
                        value_matches_ty_memo(
                            v,
                            t,
                            linked,
                            aliases,
                            &mut HashSet::new(),
                            exact,
                            memo,
                            &mut child_hit_cycle,
                        )
                    })
            }
            Value::RefHandle {
                kind, realized_ty, ..
            } => {
                *kind == super::handles::handle_kind::TUPLE
                    && match realized_ty.as_deref() {
                        Some(actual) => realized_ty_matches_described_invariant(actual, ty, linked),
                        None => true,
                    }
            }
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
                realized_ty,
                ..
            } => {
                let is_opaque = linked
                    .described(*id)
                    .is_some_and(|d| matches!(d.kind, TypeKind::Opaque));
                let kind_ok = *kind == super::handles::handle_kind::INSTANCE
                    || (is_opaque && *kind == super::handles::handle_kind::OBJECT);
                kind_ok
                    && match realized_ty.as_deref() {
                        Some(actual) => realized_ty_matches_described_invariant(actual, ty, linked),
                        None => {
                            *type_id == *id
                                || class.as_deref().is_some_and(|c| {
                                    linked
                                        .described_by_name(c)
                                        .is_some_and(|(cid, _)| cid == *id)
                                })
                        }
                    }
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
                                // `sub` is a temporary stack `DescribedTy` (and `field_aliases`
                                // may extend `aliases`), so use a fresh memo via `value_matches_ty`.
                                let sub = substitute_described_ty(fty, args);
                                with_alias_defs(&sub, aliases, |field_aliases| {
                                    match fields.iter().find(|(n, _)| n == fname) {
                                        Some((_, v)) => value_matches_ty(
                                            v,
                                            &sub,
                                            linked,
                                            field_aliases,
                                            &mut HashSet::new(),
                                            exact,
                                        ),
                                        None => value_matches_ty(
                                            &Value::Null,
                                            &sub,
                                            linked,
                                            field_aliases,
                                            &mut HashSet::new(),
                                            exact,
                                        ),
                                    }
                                })
                            }),
                            _ => false,
                        }
                })
            }
            Value::RefHandle {
                kind,
                type_id,
                class,
                realized_ty,
                ..
            } => {
                *kind == super::handles::handle_kind::INSTANCE
                    && match realized_ty.as_deref() {
                        Some(actual) => realized_ty_matches_described_invariant(actual, ty, linked),
                        None => {
                            *type_id == *id
                                || class.as_deref().is_some_and(|c| {
                                    linked
                                        .described_by_name(c)
                                        .is_some_and(|(cid, _)| cid == *id)
                                })
                        }
                    }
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
        DescribedTy::Interface(..) => match value {
            Value::Instance { .. } | Value::Object { .. } | Value::Handle { .. } => true,
            Value::RefHandle { kind, .. } => matches!(
                *kind,
                super::handles::handle_kind::INSTANCE | super::handles::handle_kind::OBJECT
            ),
            _ => false,
        },
        DescribedTy::Function {
            params,
            returns,
            throws,
        } => match value {
            Value::Handle { kind, .. } => *kind == super::handles::handle_kind::FUNCTION,
            Value::RefHandle {
                kind, realized_ty, ..
            } => {
                *kind == super::handles::handle_kind::FUNCTION
                    && match realized_ty.as_deref() {
                        Some(actual) => realized_fn_matches_described(
                            actual,
                            params.as_deref(),
                            returns,
                            throws,
                            linked,
                            exact,
                        ),
                        None => true,
                    }
            }
            _ => false,
        },
        DescribedTy::Future(of, throws) => match value {
            Value::Handle { kind, .. } => *kind == super::handles::handle_kind::FUTURE,
            Value::RefHandle {
                kind, realized_ty, ..
            } => {
                *kind == super::handles::handle_kind::FUTURE
                    && match realized_ty.as_deref() {
                        Some(actual) => {
                            realized_future_matches_described(actual, of, throws, linked, exact)
                        }
                        None => true,
                    }
            }
            _ => false,
        },
        DescribedTy::TypeParam(_) | DescribedTy::Other(_) => false,
    };
    if local_hit_cycle && !visiting_empty && !matched {
        *hit_cycle = true;
    }
    if visiting_empty || matched || !local_hit_cycle {
        memo.insert(key, matched);
    }
    matched
}

fn collect_list_arms<'a>(
    ty: &'a DescribedTy,
    aliases: &HashMap<&'a str, &'a DescribedTy>,
    visited: &mut HashSet<&'a str>,
    out: &mut Vec<&'a DescribedTy>,
) {
    match ty {
        DescribedTy::List(elem) => out.push(elem.as_ref()),
        DescribedTy::Optional(inner) => collect_list_arms(inner, aliases, visited, out),
        DescribedTy::Union(members) => {
            for m in members {
                collect_list_arms(m, aliases, visited, out);
            }
        }
        DescribedTy::Alias {
            qualified_name,
            body,
        } => {
            if visited.insert(qualified_name.as_str()) {
                collect_list_arms(body, aliases, visited, out);
            }
        }
        DescribedTy::RecursiveAlias(qn) => {
            if visited.insert(qn.as_str())
                && let Some(&body) = aliases.get(qn.as_str())
            {
                collect_list_arms(body, aliases, visited, out);
            }
        }
        _ => {}
    }
}

fn resolve_expected_list<'a>(
    expected: Option<&'a DescribedTy>,
    items: &[Value],
    linked: &Linked,
    aliases: &HashMap<&'a str, &'a DescribedTy>,
) -> Option<&'a DescribedTy> {
    let mut arms = Vec::new();
    collect_list_arms(expected?, aliases, &mut HashSet::new(), &mut arms);
    match arms.as_slice() {
        [] => None,
        [only] => Some(*only),
        many => {
            let mut memo = MatchMemo::new();
            for exact in [true, false] {
                if let Some(&elem) = many.iter().find(|&&elem| {
                    (!exact || !is_unresolved_dynamic(elem, aliases))
                        && items.iter().all(|v| {
                            let mut hit_cycle = false;
                            value_matches_ty_memo(
                                v,
                                elem,
                                linked,
                                aliases,
                                &mut HashSet::new(),
                                exact,
                                &mut memo,
                                &mut hit_cycle,
                            )
                        })
                }) {
                    return Some(elem);
                }
            }
            None
        }
    }
}

fn collect_map_arms<'a>(
    ty: &'a DescribedTy,
    aliases: &HashMap<&'a str, &'a DescribedTy>,
    visited: &mut HashSet<&'a str>,
    out: &mut Vec<(&'a DescribedTy, &'a DescribedTy)>,
) {
    match ty {
        DescribedTy::Map(k, v) => out.push((k.as_ref(), v.as_ref())),
        DescribedTy::Optional(inner) => collect_map_arms(inner, aliases, visited, out),
        DescribedTy::Union(members) => {
            for m in members {
                collect_map_arms(m, aliases, visited, out);
            }
        }
        DescribedTy::Alias {
            qualified_name,
            body,
        } => {
            if visited.insert(qualified_name.as_str()) {
                collect_map_arms(body, aliases, visited, out);
            }
        }
        DescribedTy::RecursiveAlias(qn) => {
            if visited.insert(qn.as_str())
                && let Some(&body) = aliases.get(qn.as_str())
            {
                collect_map_arms(body, aliases, visited, out);
            }
        }
        _ => {}
    }
}

fn resolve_expected_map<'a>(
    expected: Option<&'a DescribedTy>,
    entries: &[(Value, Value)],
    linked: &Linked,
    aliases: &HashMap<&'a str, &'a DescribedTy>,
) -> Option<(&'a DescribedTy, &'a DescribedTy)> {
    let mut arms = Vec::new();
    collect_map_arms(expected?, aliases, &mut HashSet::new(), &mut arms);
    match arms.as_slice() {
        [] => None,
        [only] => Some(*only),
        many => {
            let mut memo = MatchMemo::new();
            for exact in [true, false] {
                if let Some(&(k_ty, v_ty)) = many.iter().find(|&&(k_ty, v_ty)| {
                    (!exact || !is_unresolved_dynamic(v_ty, aliases))
                        && entries.iter().all(|(k, v)| {
                            let mut k_cycle = false;
                            let mut v_cycle = false;
                            value_matches_ty_memo(
                                k,
                                k_ty,
                                linked,
                                aliases,
                                &mut HashSet::new(),
                                exact,
                                &mut memo,
                                &mut k_cycle,
                            ) && value_matches_ty_memo(
                                v,
                                v_ty,
                                linked,
                                aliases,
                                &mut HashSet::new(),
                                exact,
                                &mut memo,
                                &mut v_cycle,
                            )
                        })
                }) {
                    return Some((k_ty, v_ty));
                }
            }
            None
        }
    }
}

fn collect_tuple_arms<'a>(
    ty: &'a DescribedTy,
    arity: usize,
    aliases: &HashMap<&'a str, &'a DescribedTy>,
    visited: &mut HashSet<&'a str>,
    out: &mut Vec<&'a [DescribedTy]>,
) {
    match ty {
        DescribedTy::Tuple(items) if items.len() == arity => out.push(items.as_slice()),
        DescribedTy::Optional(inner) => collect_tuple_arms(inner, arity, aliases, visited, out),
        DescribedTy::Union(members) => {
            for m in members {
                collect_tuple_arms(m, arity, aliases, visited, out);
            }
        }
        DescribedTy::Alias {
            qualified_name,
            body,
        } => {
            if visited.insert(qualified_name.as_str()) {
                collect_tuple_arms(body, arity, aliases, visited, out);
            }
        }
        DescribedTy::RecursiveAlias(qn) => {
            if visited.insert(qn.as_str())
                && let Some(&body) = aliases.get(qn.as_str())
            {
                collect_tuple_arms(body, arity, aliases, visited, out);
            }
        }
        _ => {}
    }
}

fn resolve_expected_tuple<'a>(
    expected: Option<&'a DescribedTy>,
    items: &[Value],
    linked: &Linked,
    aliases: &HashMap<&'a str, &'a DescribedTy>,
) -> Option<&'a [DescribedTy]> {
    let mut arms = Vec::new();
    collect_tuple_arms(
        expected?,
        items.len(),
        aliases,
        &mut HashSet::new(),
        &mut arms,
    );
    match arms.as_slice() {
        [] => None,
        [only] => Some(*only),
        many => {
            let mut memo = MatchMemo::new();
            for exact in [true, false] {
                if let Some(&item_tys) = many.iter().find(|&&item_tys| {
                    (!exact || !item_tys.iter().all(|t| is_unresolved_dynamic(t, aliases)))
                        && items.iter().zip(item_tys).all(|(v, t)| {
                            let mut hit_cycle = false;
                            value_matches_ty_memo(
                                v,
                                t,
                                linked,
                                aliases,
                                &mut HashSet::new(),
                                exact,
                                &mut memo,
                                &mut hit_cycle,
                            )
                        })
                }) {
                    return Some(item_tys);
                }
            }
            None
        }
    }
}

fn collect_generic_arms<'a>(
    ty: &'a DescribedTy,
    class_id: u32,
    aliases: &HashMap<&'a str, &'a DescribedTy>,
    visited: &mut HashSet<&'a str>,
    out: &mut Vec<&'a [DescribedTy]>,
) {
    match ty {
        DescribedTy::Generic(id, args) if *id == class_id => out.push(args.as_slice()),
        DescribedTy::Optional(inner) => {
            collect_generic_arms(inner, class_id, aliases, visited, out);
        }
        DescribedTy::Union(members) => {
            for m in members {
                collect_generic_arms(m, class_id, aliases, visited, out);
            }
        }
        DescribedTy::Alias {
            qualified_name,
            body,
        } => {
            if visited.insert(qualified_name.as_str()) {
                collect_generic_arms(body, class_id, aliases, visited, out);
            }
        }
        DescribedTy::RecursiveAlias(qn) => {
            if visited.insert(qn.as_str())
                && let Some(&body) = aliases.get(qn.as_str())
            {
                collect_generic_arms(body, class_id, aliases, visited, out);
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
    aliases: &HashMap<&'a str, &'a DescribedTy>,
) -> Option<&'a [DescribedTy]> {
    let mut arms = Vec::new();
    collect_generic_arms(expected?, class_id, aliases, &mut HashSet::new(), &mut arms);
    match arms.as_slice() {
        [] => None,
        [only] => Some(*only),
        many => {
            for exact in [true, false] {
                if let Some(&args) = many.iter().find(|&&args| {
                    (!exact || !args.iter().all(|t| is_unresolved_dynamic(t, aliases)))
                        && declared.iter().all(|(fname, fty)| {
                            let sub = substitute_described_ty(fty, args);
                            with_alias_defs(&sub, aliases, |field_aliases| {
                                match fields.iter().find(|(n, _)| n == fname) {
                                    Some((_, v)) => value_matches_ty(
                                        v,
                                        &sub,
                                        linked,
                                        field_aliases,
                                        &mut HashSet::new(),
                                        exact,
                                    ),
                                    None => value_matches_ty(
                                        &Value::Null,
                                        &sub,
                                        linked,
                                        field_aliases,
                                        &mut HashSet::new(),
                                        exact,
                                    ),
                                }
                            })
                        })
                }) {
                    return Some(args);
                }
            }
            None
        }
    }
}

fn contains_type_param(ty: &DescribedTy) -> bool {
    match ty {
        DescribedTy::TypeParam(_) => true,
        DescribedTy::Optional(inner)
        | DescribedTy::List(inner)
        | DescribedTy::Alias { body: inner, .. } => contains_type_param(inner),
        DescribedTy::Map(k, v) | DescribedTy::Future(k, v) => {
            contains_type_param(k) || contains_type_param(v)
        }
        DescribedTy::Tuple(items) | DescribedTy::Union(items) | DescribedTy::Generic(_, items) => {
            items.iter().any(contains_type_param)
        }
        DescribedTy::Function {
            params,
            returns,
            throws,
        } => {
            params
                .as_deref()
                .is_some_and(|ps| ps.iter().any(contains_type_param))
                || contains_type_param(returns)
                || contains_type_param(throws)
        }
        _ => false,
    }
}

fn is_generic_class_def(def: &TypeDef) -> bool {
    def.type_params > 0
        || matches!(
            &def.kind,
            TypeKind::Class(fields) if fields.iter().any(|(_, fty)| contains_type_param(fty))
        )
}

fn resolve_wire_head_def<'a>(linked: &'a Linked, head: &WireHead) -> Option<(u32, &'a TypeDef)> {
    if let Some(id) = head.describe_type_id {
        return linked.described(id).map(|def| (id, def));
    }
    if head.type_tag == 0 && !head.qualified_name.is_empty() {
        return linked.described_by_name(&head.qualified_name).or_else(|| {
            head.qualified_name
                .strip_prefix("user.")
                .and_then(|s| linked.described_by_name(s))
        });
    }
    None
}

fn realized_ty_to_describe_json(linked: &Linked, ty: &RealizedTy) -> Option<Json> {
    Some(match ty {
        RealizedTy::Int => serde_json::json!({"kind": "int"}),
        RealizedTy::Bigint => serde_json::json!({"kind": "bigint"}),
        RealizedTy::Float => serde_json::json!({"kind": "float"}),
        RealizedTy::String => serde_json::json!({"kind": "string"}),
        RealizedTy::Bool => serde_json::json!({"kind": "bool"}),
        RealizedTy::Null => serde_json::json!({"kind": "null"}),
        RealizedTy::Uint8Array => serde_json::json!({"kind": "bytes"}),
        RealizedTy::Type => serde_json::json!({"kind": "type"}),
        RealizedTy::Unknown => serde_json::json!({"kind": "unknown"}),
        RealizedTy::Never => serde_json::json!({"kind": "never"}),
        RealizedTy::Resource | RealizedTy::PromptAst => return None,
        RealizedTy::Literal(lit, _) => match lit {
            Literal::Bool(b) => serde_json::json!({"kind": "literal", "value": b}),
            Literal::Int(i) => serde_json::json!({"kind": "literal", "value": i}),
            Literal::String(s) => serde_json::json!({"kind": "literal", "value": s}),
            Literal::Bigint(n) => {
                serde_json::json!({"kind": "literal", "value": n.to_string(), "bigint": true})
            }
            Literal::Float(s) => {
                let f: f64 = s.parse().ok()?;
                let n = serde_json::Number::from_f64(f)?;
                serde_json::json!({"kind": "literal", "value": n})
            }
        },
        RealizedTy::Class(head, args) => {
            if head.qualified_name == "baml.host.Value" && args.is_empty() {
                return Some(serde_json::json!({"kind": "host_value"}));
            }
            let (id, def) = resolve_wire_head_def(linked, head)?;
            if !matches!(def.kind, TypeKind::Class(_) | TypeKind::Opaque) {
                return None;
            }
            if args.is_empty() {
                if matches!(def.kind, TypeKind::Class(_)) && is_generic_class_def(def) {
                    return None;
                }
                serde_json::json!({"kind": "class", "id": id})
            } else {
                if matches!(def.kind, TypeKind::Class(_))
                    && def.type_params != args.len()
                    && !(def.type_params == 0 && is_generic_class_def(def))
                {
                    return None;
                }
                let args_json: Vec<Json> = args
                    .iter()
                    .map(|a| realized_ty_to_describe_json(linked, a))
                    .collect::<Option<_>>()?;
                serde_json::json!({"kind": "class", "id": id, "args": args_json})
            }
        }
        RealizedTy::Interface(head, generics, assoc) => {
            let (id, _) = resolve_wire_head_def(linked, head)?;
            let mut obj = serde_json::json!({"kind": "interface", "id": id});
            if !generics.is_empty() {
                let args_json: Vec<Json> = generics
                    .iter()
                    .map(|a| realized_ty_to_describe_json(linked, a))
                    .collect::<Option<_>>()?;
                obj["args"] = serde_json::Value::Array(args_json);
            }
            if !assoc.is_empty() {
                let assoc_json: Vec<Json> = assoc
                    .iter()
                    .map(|(k, v)| {
                        Some(serde_json::json!([
                            k,
                            realized_ty_to_describe_json(linked, v)?
                        ]))
                    })
                    .collect::<Option<_>>()?;
                obj["associated_types"] = serde_json::Value::Array(assoc_json);
            }
            obj
        }
        RealizedTy::Enum(head) => {
            let (id, def) = resolve_wire_head_def(linked, head)?;
            if !matches!(def.kind, TypeKind::Enum(_)) {
                return None;
            }
            serde_json::json!({"kind": "enum", "id": id})
        }
        RealizedTy::EnumVariant(head, variant) => {
            let (id, def) = resolve_wire_head_def(linked, head)?;
            let TypeKind::Enum(variants) = &def.kind else {
                return None;
            };
            let v_idx = variants.iter().position(|v| v == variant)?;
            serde_json::json!({"kind": "enum", "id": id, "variant": v_idx})
        }
        RealizedTy::List(elem) => serde_json::json!({
            "kind": "list",
            "of": realized_ty_to_describe_json(linked, elem)?,
        }),
        RealizedTy::Map { key, value } => serde_json::json!({
            "kind": "map",
            "key": realized_ty_to_describe_json(linked, key)?,
            "value": realized_ty_to_describe_json(linked, value)?,
        }),
        RealizedTy::Tuple(items) => serde_json::json!({
            "kind": "tuple",
            "items": items
                .iter()
                .map(|t| realized_ty_to_describe_json(linked, t))
                .collect::<Option<Vec<_>>>()?,
        }),
        RealizedTy::Union(members) => serde_json::json!({
            "kind": "union",
            "members": members
                .iter()
                .map(|m| realized_ty_to_describe_json(linked, m))
                .collect::<Option<Vec<_>>>()?,
        }),
        RealizedTy::Function {
            params,
            ret,
            throws,
        } => {
            if params.iter().any(|p| p.mode != FunctionParamMode::Required) {
                return None;
            }
            serde_json::json!({
                "kind": "function",
                "params": params
                    .iter()
                    .map(|p| realized_ty_to_describe_json(linked, &p.ty))
                    .collect::<Option<Vec<_>>>()?,
                "returns": realized_ty_to_describe_json(linked, ret)?,
                "throws": realized_ty_to_describe_json(linked, throws)?,
            })
        }
        RealizedTy::Future(of, throws) => serde_json::json!({
            "kind": "future",
            "of": realized_ty_to_describe_json(linked, of)?,
            "throws": realized_ty_to_describe_json(linked, throws)?,
        }),
        RealizedTy::TypeAlias(head) => {
            if head.qualified_name.is_empty() {
                return None;
            }
            serde_json::json!({"kind": "alias", "qualified_name": head.qualified_name})
        }
    })
}

fn inferred_map_key_json(linked: &Linked, entries: &[(Value, Value)]) -> Json {
    let Some((first_key, _)) = entries.first() else {
        return serde_json::json!({"kind": "string"});
    };
    match first_key {
        Value::String(_) if entries.iter().all(|(k, _)| matches!(k, Value::String(_))) => {
            serde_json::json!({"kind": "string"})
        }
        Value::Int(_) if entries.iter().all(|(k, _)| matches!(k, Value::Int(_))) => {
            serde_json::json!({"kind": "int"})
        }
        Value::Bool(_) if entries.iter().all(|(k, _)| matches!(k, Value::Bool(_))) => {
            serde_json::json!({"kind": "bool"})
        }
        Value::Enum { name, .. } => {
            let Some((id, def)) = linked.described_by_name(name) else {
                return serde_json::json!({"kind": "unknown"});
            };
            if !matches!(def.kind, TypeKind::Enum(_)) {
                return serde_json::json!({"kind": "unknown"});
            }
            let all_same_enum = entries.iter().all(|(k, _)| {
                matches!(
                    k,
                    Value::Enum { name: n, .. }
                        if linked.described_by_name(n).is_some_and(|(eid, _)| eid == id)
                )
            });
            if all_same_enum {
                serde_json::json!({"kind": "enum", "id": id})
            } else {
                serde_json::json!({"kind": "unknown"})
            }
        }
        _ => serde_json::json!({"kind": "unknown"}),
    }
}

fn infer_value_describe_json(linked: &Linked, value: &Value) -> Json {
    match value {
        Value::Null => serde_json::json!({"kind": "null"}),
        Value::Bool(_) => serde_json::json!({"kind": "bool"}),
        Value::Int(_) => serde_json::json!({"kind": "int"}),
        Value::Float(_) => serde_json::json!({"kind": "float"}),
        Value::String(_) => serde_json::json!({"kind": "string"}),
        Value::Bytes(_) => serde_json::json!({"kind": "bytes"}),
        Value::BigInt(_) => serde_json::json!({"kind": "bigint"}),
        Value::HostValue(_) => serde_json::json!({"kind": "host_value"}),
        Value::Enum { name, .. } => match linked.described_by_name(name) {
            Some((id, def)) if matches!(def.kind, TypeKind::Enum(_)) => {
                serde_json::json!({"kind": "enum", "id": id})
            }
            _ => serde_json::json!({"kind": "unknown"}),
        },
        Value::Instance { class, .. } => match linked.described_by_name(class) {
            Some((id, def))
                if matches!(def.kind, TypeKind::Class(_)) && !is_generic_class_def(def) =>
            {
                serde_json::json!({"kind": "class", "id": id})
            }
            _ => serde_json::json!({"kind": "unknown"}),
        },
        Value::Object { class, .. } => match linked.described_by_name(class) {
            Some((id, def)) if def.type_params == 0 && matches!(def.kind, TypeKind::Opaque) => {
                serde_json::json!({"kind": "class", "id": id})
            }
            _ => serde_json::json!({"kind": "unknown"}),
        },
        Value::List(_) => serde_json::json!({"kind": "list", "of": {"kind": "unknown"}}),
        Value::Map(entries) => serde_json::json!({
            "kind": "map",
            "key": inferred_map_key_json(linked, entries),
            "value": {"kind": "unknown"},
        }),
        Value::Tuple(items) => serde_json::json!({
            "kind": "tuple",
            "items": items
                .iter()
                .map(|item| infer_value_describe_json(linked, item))
                .collect::<Vec<_>>(),
        }),
        Value::RefHandle { realized_ty, .. } => realized_ty
            .as_deref()
            .and_then(|rt| realized_ty_to_describe_json(linked, rt))
            .unwrap_or_else(|| serde_json::json!({"kind": "unknown"})),
        Value::Handle { .. } => serde_json::json!({"kind": "unknown"}),
    }
}

fn encode_dynamic_typed<'a, A: DynamicAlloc>(
    value: &Value,
    expected: Option<&'a DescribedTy>,
    aliases: &HashMap<&'a str, &'a DescribedTy>,
    w: &mut Writer<'_>,
    alloc: &A,
) {
    if let Some(exp) = expected
        && contains_alias(exp)
    {
        let mut extended = aliases.clone();
        collect_alias_defs(exp, &mut extended);
        encode_dynamic_typed_inner(value, expected, &extended, w, alloc);
        return;
    }
    encode_dynamic_typed_inner(value, expected, aliases, w, alloc);
}

fn encode_dynamic_typed_inner<'a, A: DynamicAlloc>(
    value: &Value,
    expected: Option<&'a DescribedTy>,
    aliases: &HashMap<&'a str, &'a DescribedTy>,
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
            let elem_ty = resolve_expected_list(expected, items, w.linked(), aliases);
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
                    encode_dynamic_typed(item, elem_ty, aliases, iw, alloc);
                }
            });
            match res {
                Ok(h) => w.slot_handle(&h),
                Err(e) => w.refuse(e.to_string()),
            }
        }
        Value::Map(entries) => {
            let kv_ty = resolve_expected_map(expected, entries, w.linked(), aliases);
            let type_json = match kv_ty {
                Some((k_ty, v_ty)) => serde_json::json!({
                    "kind": "map",
                    "key": k_ty.to_describe_json(),
                    "value": v_ty.to_describe_json(),
                })
                .to_string(),
                None => serde_json::json!({
                    "kind": "map",
                    "key": inferred_map_key_json(w.linked(), entries),
                    "value": {"kind": "unknown"},
                })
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
                    encode_dynamic_typed(k, k_ty, aliases, iw, alloc);
                    encode_dynamic_typed(v, v_ty, aliases, iw, alloc);
                }
            });
            match res {
                Ok(h) => w.slot_handle(&h),
                Err(e) => w.refuse(e.to_string()),
            }
        }
        Value::Tuple(items) => {
            let item_tys = resolve_expected_tuple(expected, items, w.linked(), aliases);
            let item_tys_json: Vec<Json> = match item_tys {
                Some(tys) => tys.iter().map(DescribedTy::to_describe_json).collect(),
                None => items
                    .iter()
                    .map(|item| infer_value_describe_json(w.linked(), item))
                    .collect(),
            };
            let tj = serde_json::json!({"kind": "tuple", "items": item_tys_json}).to_string();
            let linked = std::sync::Arc::clone(w.linked_arc());
            let res = alloc.alloc_typed(&linked, &tj, |iw| {
                iw.count(items.len());
                for (i, item) in items.iter().enumerate() {
                    let exp = item_tys.and_then(|tys| tys.get(i));
                    encode_dynamic_typed(item, exp, aliases, iw, alloc);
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
            let generic_args =
                resolve_expected_generic(expected, id, declared, fields, w.linked(), aliases)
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
                        Some((_, v)) => {
                            encode_dynamic_typed(v, Some(field_ty), aliases, iw, alloc);
                        }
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
            let aliases = HashMap::new();
            encode_dynamic_typed(value, None, &aliases, &mut w, &alloc);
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

    fn test_ref_handle(
        id: u64,
        kind: u8,
        type_id: u32,
        class: Option<&str>,
        realized_ty: Option<RealizedTy>,
    ) -> Value {
        Value::RefHandle {
            handle: Handle::new(id, 0, None),
            kind,
            type_id,
            class: class.map(str::to_string),
            realized_ty: realized_ty.map(Arc::new),
        }
    }

    #[test]
    fn encode_dynamic_disambiguates_union_arms_using_ref_handle_realized_ty() {
        use crate::handles::handle_kind;

        let desc = json!({
            "format": 7,
            "functions": [],
            "types": [
                {
                    "id": 0, "kind": "class", "name": "Box", "qualified_name": "Box",
                    "type_params": 1,
                    "fields": [
                        {"name": "value", "type": {"kind": "erased", "type_param": 0}}
                    ]
                },
                {
                    "id": 1, "kind": "class", "name": "Plain", "qualified_name": "Plain",
                    "fields": [
                        {"name": "x", "type": {"kind": "int"}}
                    ]
                },
                {
                    "id": 2, "kind": "class", "name": "RefHandleUnions", "qualified_name": "RefHandleUnions",
                    "fields": [
                        {
                            "name": "list_union",
                            "type": {"kind": "union", "members": [
                                {"kind": "list", "of": {"kind": "list", "of": {"kind": "int"}}},
                                {"kind": "list", "of": {"kind": "list", "of": {"kind": "string"}}}
                            ]}
                        },
                        {
                            "name": "map_union",
                            "type": {"kind": "union", "members": [
                                {"kind": "list", "of": {"kind": "map", "key": {"kind": "string"}, "value": {"kind": "int"}}},
                                {"kind": "list", "of": {"kind": "map", "key": {"kind": "string"}, "value": {"kind": "string"}}}
                            ]}
                        },
                        {
                            "name": "tuple_union",
                            "type": {"kind": "union", "members": [
                                {"kind": "list", "of": {"kind": "tuple", "items": [{"kind": "int"}, {"kind": "int"}]}},
                                {"kind": "list", "of": {"kind": "tuple", "items": [{"kind": "string"}, {"kind": "string"}]}}
                            ]}
                        },
                        {
                            "name": "generic_union",
                            "type": {"kind": "union", "members": [
                                {"kind": "list", "of": {"kind": "class", "id": 0, "name": "Box", "args": [{"kind": "int"}]}},
                                {"kind": "list", "of": {"kind": "class", "id": 0, "name": "Box", "args": [{"kind": "string"}]}}
                            ]}
                        },
                        {
                            "name": "fn_union",
                            "type": {"kind": "union", "members": [
                                {"kind": "list", "of": {
                                    "kind": "function",
                                    "signature": {
                                        "params": [{"kind": "int"}],
                                        "returns": {"kind": "int"},
                                        "throws": {"kind": "string"}
                                    }
                                }},
                                {"kind": "list", "of": {
                                    "kind": "function",
                                    "signature": {
                                        "params": [{"kind": "string"}],
                                        "returns": {"kind": "int"},
                                        "throws": {"kind": "string"}
                                    }
                                }}
                            ]}
                        },
                        {
                            "name": "fn_throws_exact_union",
                            "type": {"kind": "union", "members": [
                                {"kind": "list", "of": {
                                    "kind": "function",
                                    "signature": {
                                        "params": [{"kind": "int"}],
                                        "returns": {"kind": "int"},
                                        "throws": {"kind": "string"}
                                    }
                                }},
                                {"kind": "list", "of": {
                                    "kind": "function",
                                    "signature": {
                                        "params": [{"kind": "int"}],
                                        "returns": {"kind": "int"},
                                        "throws": {"kind": "never"}
                                    }
                                }}
                            ]}
                        },
                        {
                            "name": "future_union",
                            "type": {"kind": "union", "members": [
                                {"kind": "list", "of": {"kind": "future", "of": {"kind": "int"}, "throws": {"kind": "string"}}},
                                {"kind": "list", "of": {"kind": "future", "of": {"kind": "string"}, "throws": {"kind": "string"}}}
                            ]}
                        },
                        {
                            "name": "box_tuple_union",
                            "type": {"kind": "union", "members": [
                                {"kind": "tuple", "items": [{"kind": "class", "id": 0, "name": "Box", "args": [{"kind": "int"}]}, {"kind": "int"}]},
                                {"kind": "tuple", "items": [{"kind": "class", "id": 0, "name": "Box", "args": [{"kind": "string"}]}, {"kind": "int"}]}
                            ]}
                        }
                    ]
                }
            ]
        });
        let program: &'static Program = Box::leak(Box::new(Program {
            functions: &[],
            types: &[],
        }));
        let linked = Arc::new(Linked::new(program, &desc, None));

        let str_list_handle = test_ref_handle(
            10,
            handle_kind::LIST,
            u32::MAX,
            None,
            Some(RealizedTy::List(Box::new(RealizedTy::String))),
        );
        let str_map_handle = test_ref_handle(
            11,
            handle_kind::MAP,
            u32::MAX,
            None,
            Some(RealizedTy::Map {
                key: Box::new(RealizedTy::String),
                value: Box::new(RealizedTy::String),
            }),
        );
        let str_tuple_handle = test_ref_handle(
            12,
            handle_kind::TUPLE,
            u32::MAX,
            None,
            Some(RealizedTy::Tuple(Box::new([
                RealizedTy::String,
                RealizedTy::String,
            ]))),
        );
        let box_str_handle = test_ref_handle(
            13,
            handle_kind::INSTANCE,
            0,
            Some("Box"),
            Some(RealizedTy::Class(
                WireHead::new(100, Some(0), "Box"),
                Box::new([RealizedTy::String]),
            )),
        );
        // Function with throws=Never should still match `fn(string) -> int throws string`
        // via throws assignability (`Never` -> `string`), while rejecting `fn(int) -> int`.
        let fn_str_never_handle = test_ref_handle(
            14,
            handle_kind::FUNCTION,
            u32::MAX,
            None,
            Some(RealizedTy::Function {
                params: Box::new([FunctionParamTy::required(None, RealizedTy::String)]),
                ret: Box::new(RealizedTy::Int),
                throws: Box::new(RealizedTy::Never),
            }),
        );
        // Exact throws match (`never`) should beat assignable throws match (`string`).
        let fn_int_never_handle = test_ref_handle(
            15,
            handle_kind::FUNCTION,
            u32::MAX,
            None,
            Some(RealizedTy::Function {
                params: Box::new([FunctionParamTy::required(None, RealizedTy::Int)]),
                ret: Box::new(RealizedTy::Int),
                throws: Box::new(RealizedTy::Never),
            }),
        );
        // Future<string, never> should select Future<string, string>[] via assignability.
        let future_str_never_handle = test_ref_handle(
            16,
            handle_kind::FUTURE,
            u32::MAX,
            None,
            Some(RealizedTy::Future(
                Box::new(RealizedTy::String),
                Box::new(RealizedTy::Never),
            )),
        );

        let val = Value::Instance {
            class: "RefHandleUnions".to_string(),
            fields: vec![
                ("list_union".to_string(), Value::List(vec![str_list_handle])),
                ("map_union".to_string(), Value::List(vec![str_map_handle])),
                (
                    "tuple_union".to_string(),
                    Value::List(vec![str_tuple_handle]),
                ),
                (
                    "generic_union".to_string(),
                    Value::List(vec![box_str_handle.clone()]),
                ),
                (
                    "fn_union".to_string(),
                    Value::List(vec![fn_str_never_handle]),
                ),
                (
                    "fn_throws_exact_union".to_string(),
                    Value::List(vec![fn_int_never_handle]),
                ),
                (
                    "future_union".to_string(),
                    Value::List(vec![future_str_never_handle]),
                ),
                (
                    "box_tuple_union".to_string(),
                    Value::Tuple(vec![box_str_handle.clone(), Value::Int(1)]),
                ),
            ],
        };

        let (_, err, log) = encode_dynamic_recording(&linked, &val);
        assert_eq!(err, None);
        assert_eq!(
            alloc_summary(&log),
            vec![
                json!({"kind": "list", "of": {"kind": "list", "of": {"kind": "string"}}}),
                json!({"kind": "list", "of": {"kind": "map", "key": {"kind": "string"}, "value": {"kind": "string"}}}),
                json!({"kind": "list", "of": {"kind": "tuple", "items": [{"kind": "string"}, {"kind": "string"}]}}),
                json!({"kind": "list", "of": {"kind": "class", "id": 0, "args": [{"kind": "string"}]}}),
                json!({"kind": "list", "of": {"kind": "function", "params": [{"kind": "string"}], "returns": {"kind": "int"}, "throws": {"kind": "string"}}}),
                json!({"kind": "list", "of": {"kind": "function", "params": [{"kind": "int"}], "returns": {"kind": "int"}, "throws": {"kind": "never"}}}),
                json!({"kind": "list", "of": {"kind": "future", "of": {"kind": "string"}, "throws": {"kind": "string"}}}),
                json!({"kind": "tuple", "items": [{"kind": "class", "id": 0, "args": [{"kind": "string"}]}, {"kind": "int"}]}),
                json!({"instance_id": 2}),
            ]
        );

        // Direct `value_matches_ty` checks: Box<string> matches Box<string> and rejects Box<int>
        // and non-generic Plain / non-generic Box.
        let aliases = HashMap::new();
        let box_int_ty = DescribedTy::Generic(0, vec![DescribedTy::Int]);
        let box_str_ty = DescribedTy::Generic(0, vec![DescribedTy::String]);
        let non_generic_box_ty = DescribedTy::Class(0);
        let plain_ty = DescribedTy::Class(1);
        assert!(!value_matches_ty(
            &box_str_handle,
            &box_int_ty,
            &linked,
            &aliases,
            &mut HashSet::new(),
            true
        ));
        assert!(value_matches_ty(
            &box_str_handle,
            &box_str_ty,
            &linked,
            &aliases,
            &mut HashSet::new(),
            true
        ));
        assert!(!value_matches_ty(
            &box_str_handle,
            &non_generic_box_ty,
            &linked,
            &aliases,
            &mut HashSet::new(),
            true
        ));
        assert!(!value_matches_ty(
            &box_str_handle,
            &plain_ty,
            &linked,
            &aliases,
            &mut HashSet::new(),
            true
        ));

        // Dummy RefHandle without `realized_ty` falls back cleanly to kind-only check.
        let untyped_list_handle = test_ref_handle(99, handle_kind::LIST, u32::MAX, None, None);
        let int_list_ty = DescribedTy::List(Box::new(DescribedTy::Int));
        assert!(value_matches_ty(
            &untyped_list_handle,
            &int_list_ty,
            &linked,
            &aliases,
            &mut HashSet::new(),
            true
        ));
    }

    #[test]
    fn encode_dynamic_preserves_recursive_alias_types_and_shape_checks() {
        use crate::{check, library::TypeDecl};

        let rec_ty_json = json!({
            "kind": "union",
            "alias": "Rec",
            "members": [
                {"kind": "int"},
                {"kind": "list", "of": {"kind": "unknown", "alias": "Rec"}}
            ]
        });
        let rec_map_ty_json = json!({
            "kind": "union",
            "alias": "RecMap",
            "members": [
                {"kind": "int"},
                {"kind": "map", "key": {"kind": "string"}, "value": {"kind": "unknown", "alias": "RecMap"}}
            ]
        });
        let rec_tuple_ty_json = json!({
            "kind": "union",
            "alias": "RecTuple",
            "members": [
                {"kind": "int"},
                {"kind": "tuple", "items": [{"kind": "string"}, {"kind": "unknown", "alias": "RecTuple"}]}
            ]
        });
        let int_tree_json = json!({
            "kind": "union",
            "alias": "IntTree",
            "members": [
                {"kind": "int"},
                {"kind": "list", "of": {"kind": "unknown", "alias": "IntTree"}}
            ]
        });
        let str_tree_json = json!({
            "kind": "union",
            "alias": "StrTree",
            "members": [
                {"kind": "string"},
                {"kind": "list", "of": {"kind": "unknown", "alias": "StrTree"}}
            ]
        });

        let desc = json!({
            "format": 7,
            "functions": [],
            "types": [
                {
                    "id": 0, "kind": "class", "name": "C", "qualified_name": "C",
                    "fields": [
                        {"name": "r", "type": rec_ty_json}
                    ]
                },
                {
                    "id": 1, "kind": "class", "name": "MapHolder", "qualified_name": "MapHolder",
                    "fields": [
                        {"name": "m", "type": rec_map_ty_json}
                    ]
                },
                {
                    "id": 2, "kind": "class", "name": "TupleHolder", "qualified_name": "TupleHolder",
                    "fields": [
                        {"name": "t", "type": rec_tuple_ty_json}
                    ]
                },
                {
                    "id": 3, "kind": "class", "name": "TreeUnion", "qualified_name": "TreeUnion",
                    "fields": [
                        {"name": "tree", "type": {"kind": "union", "members": [int_tree_json, str_tree_json]}}
                    ]
                }
            ]
        });
        let types: &'static [TypeDecl] = Box::leak(Box::new([
            TypeDecl {
                name: "C",
                shape: "{r:<int|unknown[]>}",
            },
            TypeDecl {
                name: "MapHolder",
                shape: "{m:<int|map<string,unknown>>}",
            },
            TypeDecl {
                name: "TupleHolder",
                shape: "{t:<int|(string,unknown)>}",
            },
        ]));
        let program: &'static Program = Box::leak(Box::new(Program {
            functions: &[],
            types,
        }));
        let linked = Arc::new(Linked::new(program, &desc, None));

        // Shape check treats RecursiveAlias as Dynamic (`unknown`) and unwraps Alias transparently.
        assert_eq!(linked.link_errors_for_tests(), Vec::<String>::new());
        let parsed_rec = DescribedTy::parse(&desc["types"][0]["fields"][0]["type"]);
        let sdk_rec = check::parse_ty("<int|unknown[]>").expect("parse sdk shape");
        assert!(check::same(&parsed_rec, &sdk_rec, &linked));
        let parsed_ref = DescribedTy::parse(&json!({"kind": "unknown", "alias": "Rec"}));
        let parsed_alias_ref =
            DescribedTy::parse(&json!({"kind": "alias", "qualified_name": "Rec"}));
        assert_eq!(parsed_ref, DescribedTy::RecursiveAlias("Rec".to_string()));
        assert_eq!(
            parsed_alias_ref,
            DescribedTy::RecursiveAlias("Rec".to_string())
        );
        assert!(check::same(&parsed_ref, &check::ShapeTy::Unknown, &linked));
        assert_eq!(
            parsed_rec.to_describe_json(),
            json!({"kind": "alias", "qualified_name": "Rec"})
        );
        assert_eq!(
            parsed_ref.to_describe_json(),
            json!({"kind": "alias", "qualified_name": "Rec"})
        );

        // 1. Single-level recursive list: `r = [1]` -> allocates `list<Rec>`.
        let c_single = Value::Instance {
            class: "C".to_string(),
            fields: vec![("r".to_string(), Value::List(vec![Value::Int(1)]))],
        };
        let (_, err, log) = encode_dynamic_recording(&linked, &c_single);
        assert_eq!(err, None);
        assert_eq!(
            alloc_summary(&log),
            vec![
                json!({"kind": "list", "of": {"kind": "alias", "qualified_name": "Rec"}}),
                json!({"instance_id": 0}),
            ]
        );

        // 2. Nested recursive list: `r = [[1], 2]` -> allocates `list<Rec>` at BOTH outer and inner levels!
        let c_nested = Value::Instance {
            class: "C".to_string(),
            fields: vec![(
                "r".to_string(),
                Value::List(vec![Value::List(vec![Value::Int(1)]), Value::Int(2)]),
            )],
        };
        let (_, err, log) = encode_dynamic_recording(&linked, &c_nested);
        assert_eq!(err, None);
        assert_eq!(
            alloc_summary(&log),
            vec![
                // Inner list: list<Rec>
                json!({"kind": "list", "of": {"kind": "alias", "qualified_name": "Rec"}}),
                // Outer list: list<Rec>
                json!({"kind": "list", "of": {"kind": "alias", "qualified_name": "Rec"}}),
                json!({"instance_id": 0}),
            ]
        );

        // 3. Inline scalar branch: `r = 1` -> encodes inline int without any list allocation.
        let c_int = Value::Instance {
            class: "C".to_string(),
            fields: vec![("r".to_string(), Value::Int(1))],
        };
        let (_, err, log) = encode_dynamic_recording(&linked, &c_int);
        assert_eq!(err, None);
        assert_eq!(alloc_summary(&log), vec![json!({"instance_id": 0})]);

        // 4. Recursive map alias: nested maps allocate `map<string, RecMap>` at every depth.
        let m_nested = Value::Instance {
            class: "MapHolder".to_string(),
            fields: vec![(
                "m".to_string(),
                Value::Map(vec![
                    (
                        Value::String("sub".to_string()),
                        Value::Map(vec![(Value::String("leaf".to_string()), Value::Int(7))]),
                    ),
                    (Value::String("flat".to_string()), Value::Int(3)),
                ]),
            )],
        };
        let (_, err, log) = encode_dynamic_recording(&linked, &m_nested);
        assert_eq!(err, None);
        assert_eq!(
            alloc_summary(&log),
            vec![
                json!({"kind": "map", "key": {"kind": "string"}, "value": {"kind": "alias", "qualified_name": "RecMap"}}),
                json!({"kind": "map", "key": {"kind": "string"}, "value": {"kind": "alias", "qualified_name": "RecMap"}}),
                json!({"instance_id": 1}),
            ]
        );

        // 5. Recursive tuple alias: nested tuples allocate `(string, RecTuple)` at every depth.
        let t_nested = Value::Instance {
            class: "TupleHolder".to_string(),
            fields: vec![(
                "t".to_string(),
                Value::Tuple(vec![
                    Value::String("outer".to_string()),
                    Value::Tuple(vec![Value::String("inner".to_string()), Value::Int(9)]),
                ]),
            )],
        };
        let (_, err, log) = encode_dynamic_recording(&linked, &t_nested);
        assert_eq!(err, None);
        assert_eq!(
            alloc_summary(&log),
            vec![
                json!({"kind": "tuple", "items": [{"kind": "string"}, {"kind": "alias", "qualified_name": "RecTuple"}]}),
                json!({"kind": "tuple", "items": [{"kind": "string"}, {"kind": "alias", "qualified_name": "RecTuple"}]}),
                json!({"instance_id": 2}),
            ]
        );

        // 6. Union of two recursive aliases disambiguates nested list values cleanly.
        let tree_val = Value::Instance {
            class: "TreeUnion".to_string(),
            fields: vec![(
                "tree".to_string(),
                Value::List(vec![Value::List(vec![Value::String("leaf".to_string())])]),
            )],
        };
        let (_, err, log) = encode_dynamic_recording(&linked, &tree_val);
        assert_eq!(err, None);
        assert_eq!(
            alloc_summary(&log),
            vec![
                json!({"kind": "list", "of": {"kind": "alias", "qualified_name": "StrTree"}}),
                json!({"kind": "list", "of": {"kind": "alias", "qualified_name": "StrTree"}}),
                json!({"instance_id": 3}),
            ]
        );
    }

    #[test]
    fn value_matches_ty_memoizes_redundant_recursive_union_alternatives() {
        let r_ty_json = json!({
            "kind": "union",
            "alias": "R",
            "members": [
                {"kind": "int"},
                {"kind": "list", "of": {"kind": "unknown", "alias": "R"}},
                {"kind": "list", "of": {"kind": "list", "of": {"kind": "unknown", "alias": "R"}}}
            ]
        });
        let desc = json!({
            "format": 7,
            "functions": [],
            "types": [
                {
                    "id": 0, "kind": "class", "name": "Holder", "qualified_name": "Holder",
                    "fields": [
                        {
                            "name": "u",
                            "type": {
                                "kind": "union",
                                "members": [
                                    {"kind": "list", "of": r_ty_json},
                                    {"kind": "list", "of": {"kind": "string"}}
                                ]
                            }
                        }
                    ]
                }
            ]
        });
        let program: &'static Program = Box::leak(Box::new(Program {
            functions: &[],
            types: &[],
        }));
        let linked = Arc::new(Linked::new(program, &desc, None));
        let r_ty = DescribedTy::parse(&r_ty_json);
        let mut aliases = HashMap::new();
        collect_alias_defs(&r_ty, &mut aliases);

        // Deep failing list (depth 40): exponential without memoization, sub-millisecond with it.
        let mut deep_bad = Value::String("bad".to_string());
        for _ in 0..40 {
            deep_bad = Value::List(vec![deep_bad]);
        }
        let start = std::time::Instant::now();
        assert!(!value_matches_ty(
            &deep_bad,
            &r_ty,
            &linked,
            &aliases,
            &mut HashSet::new(),
            true
        ));
        assert!(!value_matches_ty(
            &deep_bad,
            &r_ty,
            &linked,
            &aliases,
            &mut HashSet::new(),
            false
        ));
        assert!(
            start.elapsed() < std::time::Duration::from_secs(1),
            "value_matches_ty took {:?} on depth-40 failing recursive union",
            start.elapsed()
        );

        // Deep valid list (depth 40) and mixed-depth valid list match accurately.
        let mut deep_good = Value::Int(7);
        for _ in 0..40 {
            deep_good = Value::List(vec![deep_good]);
        }
        assert!(value_matches_ty(
            &deep_good,
            &r_ty,
            &linked,
            &aliases,
            &mut HashSet::new(),
            true
        ));
        let mixed_good = Value::List(vec![
            Value::Int(1),
            Value::List(vec![Value::Int(2), Value::List(vec![Value::Int(3)])]),
        ]);
        assert!(value_matches_ty(
            &mixed_good,
            &r_ty,
            &linked,
            &aliases,
            &mut HashSet::new(),
            true
        ));

        // Distinct union `R[] | string[]` still disambiguates both branches accurately.
        let str_list = Value::Instance {
            class: "Holder".to_string(),
            fields: vec![(
                "u".to_string(),
                Value::List(vec![Value::String("ok".to_string())]),
            )],
        };
        let (_, err, log) = encode_dynamic_recording(&linked, &str_list);
        assert_eq!(err, None);
        assert_eq!(
            alloc_summary(&log),
            vec![
                json!({"kind": "list", "of": {"kind": "string"}}),
                json!({"instance_id": 0}),
            ]
        );

        let r_list = Value::Instance {
            class: "Holder".to_string(),
            fields: vec![("u".to_string(), Value::List(vec![Value::Int(1)]))],
        };
        let (_, err, log) = encode_dynamic_recording(&linked, &r_list);
        assert_eq!(err, None);
        assert_eq!(
            alloc_summary(&log),
            vec![
                json!({"kind": "list", "of": {"kind": "alias", "qualified_name": "R"}}),
                json!({"instance_id": 0}),
            ]
        );

        // Mutual unguarded alias cycle: `A = B | string`, `B = A | int`.
        // Checking `A` on `"hi"` visits `B` while `A` is active (hitting cycle on `A`),
        // which must not poison `B`'s cached result when `B` is checked independently.
        let a_body = DescribedTy::Union(vec![
            DescribedTy::RecursiveAlias("B".to_string()),
            DescribedTy::String,
        ]);
        let b_body = DescribedTy::Union(vec![
            DescribedTy::RecursiveAlias("A".to_string()),
            DescribedTy::Int,
        ]);
        let a_ty = DescribedTy::Alias {
            qualified_name: "A".to_string(),
            body: Box::new(a_body.clone()),
        };
        let b_ty = DescribedTy::Alias {
            qualified_name: "B".to_string(),
            body: Box::new(b_body.clone()),
        };
        let mut cyc_aliases = HashMap::new();
        cyc_aliases.insert("A", &a_body);
        cyc_aliases.insert("B", &b_body);
        let hi = Value::String("hi".to_string());
        let mut memo = MatchMemo::new();
        let mut hit_cycle = false;
        assert!(value_matches_ty_memo(
            &hi,
            &a_ty,
            &linked,
            &cyc_aliases,
            &mut HashSet::new(),
            true,
            &mut memo,
            &mut hit_cycle,
        ));
        assert!(value_matches_ty_memo(
            &hi,
            &b_ty,
            &linked,
            &cyc_aliases,
            &mut HashSet::new(),
            true,
            &mut memo,
            &mut hit_cycle,
        ));
        let bad = Value::Bool(false);
        assert!(!value_matches_ty_memo(
            &bad,
            &a_ty,
            &linked,
            &cyc_aliases,
            &mut HashSet::new(),
            true,
            &mut memo,
            &mut hit_cycle,
        ));
        assert!(!value_matches_ty_memo(
            &bad,
            &b_ty,
            &linked,
            &cyc_aliases,
            &mut HashSet::new(),
            true,
            &mut memo,
            &mut hit_cycle,
        ));
    }

    #[test]
    fn encode_dynamic_infers_untyped_map_key_types_and_preserves_declared() {
        let desc = json!({
            "format": 7,
            "functions": [],
            "types": [
                {
                    "id": 0, "kind": "enum", "name": "Color", "qualified_name": "Color",
                    "variants": ["Red", "Green"]
                },
                {
                    "id": 1, "kind": "enum", "name": "Size", "qualified_name": "Size",
                    "variants": ["Small", "Large"]
                },
                {
                    "id": 2, "kind": "class", "name": "MapOwner", "qualified_name": "MapOwner",
                    "fields": [
                        {"name": "by_color", "type": {"kind": "map", "key": {"kind": "enum", "id": 0, "name": "Color"}, "value": {"kind": "int"}}},
                        {"name": "by_str", "type": {"kind": "map", "key": {"kind": "string"}, "value": {"kind": "int"}}},
                        {"name": "dyn_map", "type": {"kind": "unknown"}}
                    ]
                }
            ]
        });
        let program: &'static Program = Box::leak(Box::new(Program {
            functions: &[],
            types: &[],
        }));
        let linked = Arc::new(Linked::new(program, &desc, None));

        // 1. Uniform enum keys -> map<Color, unknown>.
        let enum_map = Value::Map(vec![
            (
                Value::Enum {
                    name: "Color".to_string(),
                    variant: "Red".to_string(),
                },
                Value::Int(1),
            ),
            (
                Value::Enum {
                    name: "Color".to_string(),
                    variant: "Green".to_string(),
                },
                Value::Int(2),
            ),
        ]);
        let (_, err, log) = encode_dynamic_recording(&linked, &enum_map);
        assert_eq!(err, None);
        assert_eq!(
            alloc_summary(&log),
            vec![
                json!({"kind": "map", "key": {"kind": "enum", "id": 0}, "value": {"kind": "unknown"}})
            ]
        );

        // 2. Uniform string keys -> map<string, unknown>.
        let str_map = Value::Map(vec![(Value::String("a".to_string()), Value::Int(1))]);
        let (_, err, log) = encode_dynamic_recording(&linked, &str_map);
        assert_eq!(err, None);
        assert_eq!(
            alloc_summary(&log),
            vec![json!({"kind": "map", "key": {"kind": "string"}, "value": {"kind": "unknown"}})]
        );

        // 3. Uniform int keys -> map<int, unknown>.
        let int_map = Value::Map(vec![(Value::Int(1), Value::String("one".to_string()))]);
        let (_, err, log) = encode_dynamic_recording(&linked, &int_map);
        assert_eq!(err, None);
        assert_eq!(
            alloc_summary(&log),
            vec![json!({"kind": "map", "key": {"kind": "int"}, "value": {"kind": "unknown"}})]
        );

        // 4. Uniform bool keys -> map<bool, unknown>.
        let bool_map = Value::Map(vec![(Value::Bool(true), Value::Int(1))]);
        let (_, err, log) = encode_dynamic_recording(&linked, &bool_map);
        assert_eq!(err, None);
        assert_eq!(
            alloc_summary(&log),
            vec![json!({"kind": "map", "key": {"kind": "bool"}, "value": {"kind": "unknown"}})]
        );

        // 5. Empty map -> map<string, unknown>.
        let empty_map = Value::Map(vec![]);
        let (_, err, log) = encode_dynamic_recording(&linked, &empty_map);
        assert_eq!(err, None);
        assert_eq!(
            alloc_summary(&log),
            vec![json!({"kind": "map", "key": {"kind": "string"}, "value": {"kind": "unknown"}})]
        );

        // 6. Mixed key types -> map<unknown, unknown>.
        let mixed_map = Value::Map(vec![
            (
                Value::Enum {
                    name: "Color".to_string(),
                    variant: "Red".to_string(),
                },
                Value::Int(1),
            ),
            (Value::String("x".to_string()), Value::Int(2)),
        ]);
        let (_, err, log) = encode_dynamic_recording(&linked, &mixed_map);
        assert_eq!(err, None);
        assert_eq!(
            alloc_summary(&log),
            vec![json!({"kind": "map", "key": {"kind": "unknown"}, "value": {"kind": "unknown"}})]
        );

        // 7. Distinct enum key types -> map<unknown, unknown>.
        let two_enums_map = Value::Map(vec![
            (
                Value::Enum {
                    name: "Color".to_string(),
                    variant: "Red".to_string(),
                },
                Value::Int(1),
            ),
            (
                Value::Enum {
                    name: "Size".to_string(),
                    variant: "Small".to_string(),
                },
                Value::Int(2),
            ),
        ]);
        let (_, err, log) = encode_dynamic_recording(&linked, &two_enums_map);
        assert_eq!(err, None);
        assert_eq!(
            alloc_summary(&log),
            vec![json!({"kind": "map", "key": {"kind": "unknown"}, "value": {"kind": "unknown"}})]
        );

        // 8. Unlisted enum key -> map<unknown, unknown>.
        let unlisted_enum_map = Value::Map(vec![(
            Value::Enum {
                name: "UnknownEnum".to_string(),
                variant: "A".to_string(),
            },
            Value::Int(1),
        )]);
        let (_, err, log) = encode_dynamic_recording(&linked, &unlisted_enum_map);
        assert_eq!(err, None);
        assert_eq!(
            alloc_summary(&log),
            vec![json!({"kind": "map", "key": {"kind": "unknown"}, "value": {"kind": "unknown"}})]
        );

        // 9. Declared map-key types remain unchanged, while `unknown` field infers enum key.
        let owner = Value::Instance {
            class: "MapOwner".to_string(),
            fields: vec![
                ("by_color".to_string(), Value::Map(vec![])),
                (
                    "by_str".to_string(),
                    Value::Map(vec![(Value::String("k".to_string()), Value::Int(1))]),
                ),
                ("dyn_map".to_string(), enum_map),
            ],
        };
        let (_, err, log) = encode_dynamic_recording(&linked, &owner);
        assert_eq!(err, None);
        assert_eq!(
            alloc_summary(&log),
            vec![
                json!({"kind": "map", "key": {"kind": "enum", "id": 0}, "value": {"kind": "int"}}),
                json!({"kind": "map", "key": {"kind": "string"}, "value": {"kind": "int"}}),
                json!({"kind": "map", "key": {"kind": "enum", "id": 0}, "value": {"kind": "unknown"}}),
                json!({"instance_id": 2}),
            ]
        );
    }

    #[test]
    fn encode_dynamic_infers_untyped_tuple_item_types_and_preserves_declared_unknown() {
        use crate::handles::handle_kind;

        let desc = json!({
            "format": 7,
            "functions": [],
            "types": [
                {
                    "id": 0, "kind": "enum", "name": "Color", "qualified_name": "Color",
                    "variants": ["Red", "Green"]
                },
                {
                    "id": 1, "kind": "class", "name": "Plain", "qualified_name": "Plain",
                    "fields": [{"name": "x", "type": {"kind": "int"}}]
                },
                {
                    "id": 2, "kind": "class", "name": "Box", "qualified_name": "Box",
                    "type_params": 1,
                    "fields": [{"name": "v", "type": {"kind": "erased", "type_param": 0}}]
                },
                {
                    "id": 3, "kind": "class", "name": "DeclaredTupleHolder", "qualified_name": "DeclaredTupleHolder",
                    "fields": [
                        {
                            "name": "pair",
                            "type": {"kind": "tuple", "items": [{"kind": "unknown"}, {"kind": "float"}]}
                        },
                        {
                            "name": "dyn_field",
                            "type": {"kind": "unknown"}
                        }
                    ]
                }
            ]
        });
        let program: &'static Program = Box::leak(Box::new(Program {
            functions: &[],
            types: &[],
        }));
        let linked = Arc::new(Linked::new(program, &desc, None));

        // 1. Top-level untyped `(int, string)` tuple emits concrete item types.
        let simple = Value::Tuple(vec![Value::Int(1), Value::String("x".to_string())]);
        let (_, err, log) = encode_dynamic_recording(&linked, &simple);
        assert_eq!(err, None);
        assert_eq!(
            alloc_summary(&log),
            vec![json!({"kind": "tuple", "items": [{"kind": "int"}, {"kind": "string"}]})]
        );

        // 2. Nested untyped tuples and rich items (enum, list, enum-keyed map, non-generic class,
        //    typed RefHandle, untyped RefHandle) match their exact encoded runtime types.
        let int_list_handle = test_ref_handle(
            20,
            handle_kind::LIST,
            u32::MAX,
            None,
            Some(RealizedTy::List(Box::new(RealizedTy::Int))),
        );
        let box_str_handle = test_ref_handle(
            21,
            handle_kind::INSTANCE,
            2,
            Some("Box"),
            Some(RealizedTy::Class(
                WireHead::new(500, Some(2), "Box"),
                Box::new([RealizedTy::String]),
            )),
        );
        let untyped_handle = test_ref_handle(22, handle_kind::OBJECT, u32::MAX, None, None);
        let unlisted_class_handle = test_ref_handle(
            23,
            handle_kind::INSTANCE,
            u32::MAX,
            Some("Plain"),
            Some(RealizedTy::Class(
                WireHead::new(999, None, "Plain"),
                Box::new([]),
            )),
        );

        let rich = Value::Tuple(vec![
            Value::Null,
            Value::Bool(true),
            Value::Float(2.5),
            Value::Bytes(vec![1, 2]),
            Value::BigInt(BigInt::from(9)),
            Value::Enum {
                name: "Color".to_string(),
                variant: "Red".to_string(),
            },
            Value::List(vec![Value::Int(1)]),
            Value::Map(vec![(
                Value::Enum {
                    name: "Color".to_string(),
                    variant: "Green".to_string(),
                },
                Value::Int(3),
            )]),
            Value::Instance {
                class: "Plain".to_string(),
                fields: vec![("x".to_string(), Value::Int(5))],
            },
            Value::Tuple(vec![Value::Int(4), Value::Bool(false)]),
            int_list_handle,
            box_str_handle,
            untyped_handle,
            unlisted_class_handle,
        ]);
        let (_, err, log) = encode_dynamic_recording(&linked, &rich);
        assert_eq!(err, None);
        assert_eq!(
            alloc_summary(&log),
            vec![
                // Child allocations in order: List, Map, Plain instance, inner Tuple.
                json!({"kind": "list", "of": {"kind": "unknown"}}),
                json!({"kind": "map", "key": {"kind": "enum", "id": 0}, "value": {"kind": "unknown"}}),
                json!({"instance_id": 1}),
                json!({"kind": "tuple", "items": [{"kind": "int"}, {"kind": "bool"}]}),
                // Outer tuple whose item types match every child allocation and handle.
                json!({
                    "kind": "tuple",
                    "items": [
                        {"kind": "null"},
                        {"kind": "bool"},
                        {"kind": "float"},
                        {"kind": "bytes"},
                        {"kind": "bigint"},
                        {"kind": "enum", "id": 0},
                        {"kind": "list", "of": {"kind": "unknown"}},
                        {"kind": "map", "key": {"kind": "enum", "id": 0}, "value": {"kind": "unknown"}},
                        {"kind": "class", "id": 1},
                        {"kind": "tuple", "items": [{"kind": "int"}, {"kind": "bool"}]},
                        {"kind": "list", "of": {"kind": "int"}},
                        {"kind": "class", "id": 2, "args": [{"kind": "string"}]},
                        {"kind": "unknown"},
                        {"kind": "unknown"}
                    ]
                }),
            ]
        );

        // 3. Generic class Value::Instance infers `unknown`, not an unparameterized class.
        assert_eq!(
            infer_value_describe_json(
                &linked,
                &Value::Instance {
                    class: "Box".to_string(),
                    fields: vec![("v".to_string(), Value::Int(1))],
                }
            ),
            json!({"kind": "unknown"})
        );

        // 4. Function RefHandle with optional param falls back to `unknown` safely.
        let fn_opt_handle = test_ref_handle(
            24,
            handle_kind::FUNCTION,
            u32::MAX,
            None,
            Some(RealizedTy::Function {
                params: Box::new([FunctionParamTy::optional(
                    Some("a".to_string()),
                    RealizedTy::Int,
                )]),
                ret: Box::new(RealizedTy::Int),
                throws: Box::new(RealizedTy::Never),
            }),
        );
        assert_eq!(
            infer_value_describe_json(&linked, &fn_opt_handle),
            json!({"kind": "unknown"})
        );

        // 5. Explicitly declared `(unknown, float)` preserves `unknown`, while `unknown` field
        //    infers concrete tuple item types.
        let holder = Value::Instance {
            class: "DeclaredTupleHolder".to_string(),
            fields: vec![
                (
                    "pair".to_string(),
                    Value::Tuple(vec![Value::Int(1), Value::Float(3.5)]),
                ),
                (
                    "dyn_field".to_string(),
                    Value::Tuple(vec![Value::Int(1), Value::String("x".to_string())]),
                ),
            ],
        };
        let (_, err, log) = encode_dynamic_recording(&linked, &holder);
        assert_eq!(err, None);
        assert_eq!(
            alloc_summary(&log),
            vec![
                json!({"kind": "tuple", "items": [{"kind": "unknown"}, {"kind": "float"}]}),
                json!({"kind": "tuple", "items": [{"kind": "int"}, {"kind": "string"}]}),
                json!({"instance_id": 3}),
            ]
        );
    }
}
