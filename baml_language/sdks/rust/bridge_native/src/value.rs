//! Values whose type is not known statically: BAML `unknown`, thrown values
//! and panics. They cross in the library's self-describing form (a tag byte,
//! then the value); an instance of a class the library lists carries its
//! fields in the typed form, which this module reads and writes by walking
//! the field types `baml_lib_describe` reports.

use num_bigint::BigInt;
use serde_json::Value as Json;

use crate::{
    error::{DecodeError, EncodeError},
    function::Handle,
    host::HostValue,
    library::{Linked, TypeKind},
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
    /// A function value or a future inside an `unknown` (tag 12): it can be
    /// released, not called or sent back. `kind` is `0` function, `1`
    /// future, `2` object.
    Handle {
        handle: Handle,
        kind: u8,
    },
    /// A `baml.host.Value`.
    HostValue(HostValue),
}

impl Value {
    /// The class name of an instance (or the enum name of an enum value).
    pub fn class_name(&self) -> Option<&str> {
        match self {
            Value::Instance { class, .. } | Value::Object { class, .. } => Some(class),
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
            _ => "<non-class error value>".to_string(),
        }
    }

    /// The class name an error reports, as today's back end names it: only
    /// for a class instance, with the program's own types under `user.`.
    pub(crate) fn error_class_name(&self) -> Option<String> {
        match self {
            Value::Instance { class, .. } | Value::Object { class, .. } => Some(error_class(class)),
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

/// A type as `baml_lib_describe` reports it.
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
    /// A bigint literal (`5n`), its value in decimal: typed bytes of a
    /// `bigint`.
    BigIntLiteral(String),
    /// `baml.host.Value`: tag 17 and a token.
    HostValue,
    /// A function type. `params` is `None` where `describe` writes the
    /// type without its parts (nested in another value: it can be released,
    /// not called).
    Function {
        params: Option<Vec<DescribedTy>>,
        returns: Box<DescribedTy>,
        throws: Box<DescribedTy>,
    },
    Class(u32),
    /// An instantiated generic class (`Box<int>`): the class and its type
    /// arguments. Its fields are the class's with the arguments substituted.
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
    /// `unknown` and interfaces: self-describing.
    Dynamic,
    /// Anything else (functions, futures, handles): cannot cross yet.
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
            // A whole parameter or result carries its parts at the top; a
            // function type inside a value under `signature`.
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
            "never" => Self::Other("never".to_string()),
            other => Self::Other(other.to_string()),
        }
    }

    /// The type with every type parameter replaced by its argument.
    pub(crate) fn substitute(&self, args: &[DescribedTy]) -> Self {
        let sub = |t: &DescribedTy| t.substitute(args);
        match self {
            Self::TypeParam(i) => args
                .get(*i as usize)
                .cloned()
                .unwrap_or_else(|| Self::Other("erased".to_string())),
            Self::Generic(id, inner) => Self::Generic(*id, inner.iter().map(sub).collect()),
            Self::Optional(t) => Self::Optional(Box::new(sub(t))),
            Self::List(t) => Self::List(Box::new(sub(t))),
            Self::Map(k, v) => Self::Map(Box::new(sub(k)), Box::new(sub(v))),
            Self::Tuple(items) => Self::Tuple(items.iter().map(sub).collect()),
            Self::Union(items) => Self::Union(items.iter().map(sub).collect()),
            Self::Function {
                params,
                returns,
                throws,
            } => Self::Function {
                params: params.as_ref().map(|p| p.iter().map(sub).collect()),
                returns: Box::new(sub(returns)),
                throws: Box::new(sub(throws)),
            },
            other => other.clone(),
        }
    }
}

const MAX_DEPTH: usize = 256;

/// Reads a value in the typed form of a described type.
pub(crate) fn decode_typed(r: &mut Reader<'_>, ty: &DescribedTy) -> Result<Value, DecodeError> {
    let linked = r.linked();
    typed(r, linked, ty, 0)
}

/// Reads a self-describing value written at a position whose declared type
/// is `ty`: where that type is a union, the library names the member (tag
/// 16, the index in its flat member list, the member's typed form), also
/// inside lists, tuples and map values.
pub(crate) fn decode_declared(r: &mut Reader<'_>, ty: &DescribedTy) -> Result<Value, DecodeError> {
    let linked = r.linked();
    declared(r, linked, ty, 0)
}

#[allow(clippy::many_single_char_names)]
fn declared(
    r: &mut Reader<'_>,
    linked: &Linked,
    ty: &DescribedTy,
    depth: usize,
) -> Result<Value, DecodeError> {
    if depth > MAX_DEPTH {
        return Err(DecodeError::TooDeep);
    }
    let d = depth + 1;
    let core = match ty {
        DescribedTy::Optional(inner) => inner.as_ref(),
        other => other,
    };
    let start = r.position();
    Ok(match (r.u8()?, core) {
        (tag::MEMBER, DescribedTy::Union(members)) => {
            let index = r.u32()?;
            let member =
                members
                    .get(index as usize)
                    .ok_or(DecodeError::InvalidUnionOptionIndex {
                        union: "union",
                        index,
                        arm_count: members.len(),
                    })?;
            typed(r, linked, member, d)?
        }
        (tag::LIST, DescribedTy::List(inner)) => {
            let n = r.count()?;
            let mut items = Vec::with_capacity(r.capacity(n));
            for _ in 0..n {
                items.push(declared(r, linked, inner, d)?);
            }
            Value::List(items)
        }
        (tag::MAP, DescribedTy::Map(_, value)) => {
            let n = r.count()?;
            let mut entries = Vec::with_capacity(r.capacity(n));
            for _ in 0..n {
                let k = dynamic(r, linked, d)?;
                let v = declared(r, linked, value, d)?;
                entries.push((k, v));
            }
            Value::Map(entries)
        }
        (tag::TUPLE, DescribedTy::Tuple(items)) => {
            let n = r.count()?;
            if n != items.len() {
                r.seek(start);
                return dynamic(r, linked, depth);
            }
            let mut out = Vec::with_capacity(n);
            for item in items {
                out.push(declared(r, linked, item, d)?);
            }
            Value::Tuple(out)
        }
        _ => {
            r.seek(start);
            dynamic(r, linked, depth)?
        }
    })
}

/// Reads a self-describing value.
pub fn decode_dynamic(r: &mut Reader<'_>) -> Result<Value, DecodeError> {
    let linked = r.linked();
    dynamic(r, linked, 0)
}

#[allow(clippy::many_single_char_names)]
fn dynamic(r: &mut Reader<'_>, linked: &Linked, depth: usize) -> Result<Value, DecodeError> {
    if depth > MAX_DEPTH {
        return Err(DecodeError::TooDeep);
    }
    let d = depth + 1;
    Ok(match r.u8()? {
        tag::NULL => Value::Null,
        tag::BOOL => Value::Bool(r.bool()?),
        tag::INT => Value::Int(r.i64()?),
        tag::FLOAT => Value::Float(r.f64()?),
        tag::STRING => Value::String(r.string()?),
        tag::BYTES => Value::Bytes(r.bytes()?),
        tag::BIGINT => Value::BigInt(r.bigint()?),
        tag::LIST => {
            let n = r.count()?;
            let mut items = Vec::with_capacity(r.capacity(n));
            for _ in 0..n {
                items.push(dynamic(r, linked, d)?);
            }
            Value::List(items)
        }
        tag::MAP => {
            let n = r.count()?;
            let mut entries = Vec::with_capacity(r.capacity(n));
            for _ in 0..n {
                let k = dynamic(r, linked, d)?;
                let v = dynamic(r, linked, d)?;
                entries.push((k, v));
            }
            Value::Map(entries)
        }
        tag::TUPLE => {
            let n = r.count()?;
            let mut items = Vec::with_capacity(r.capacity(n));
            for _ in 0..n {
                items.push(dynamic(r, linked, d)?);
            }
            Value::Tuple(items)
        }
        tag::INSTANCE => {
            let id = r.u32()?;
            instance(r, linked, id, &[], d)?
        }
        tag::ENUM => {
            let id = r.u32()?;
            let index = r.u32()?;
            enum_value(linked, id, index)?
        }
        tag::UNLISTED_INSTANCE => {
            let class = r.string()?;
            let n = r.count()?;
            let mut fields = Vec::with_capacity(r.capacity(n));
            for _ in 0..n {
                let name = r.string()?;
                fields.push((name, dynamic(r, linked, d)?));
            }
            Value::Instance { class, fields }
        }
        tag::UNLISTED_ENUM => Value::Enum {
            name: r.string()?,
            variant: r.string()?,
        },
        tag::HANDLE => {
            let handle = r.handle()?;
            Value::Handle {
                handle,
                kind: r.u8()?,
            }
        }
        tag::HOST_VALUE => Value::HostValue(HostValue::from_token(r.u64()?)?),
        other => return Err(DecodeError::UnknownTag { tag: other }),
    })
}

fn instance(
    r: &mut Reader<'_>,
    linked: &Linked,
    id: u32,
    args: &[DescribedTy],
    depth: usize,
) -> Result<Value, DecodeError> {
    let def = linked
        .described(id)
        .ok_or(DecodeError::UnknownTypeId { id })?;
    if matches!(def.kind, TypeKind::Opaque) {
        return Ok(Value::Object {
            class: def.qualified.clone(),
            handle: r.handle()?,
        });
    }
    let TypeKind::Class(fields) = &def.kind else {
        return Err(DecodeError::FqnMismatch {
            expected: "a class",
            got: def.qualified.clone(),
        });
    };
    let mut out = Vec::with_capacity(fields.len());
    for (name, ty) in fields {
        let value = if args.is_empty() {
            typed(r, linked, ty, depth)?
        } else {
            typed(r, linked, &ty.substitute(args), depth)?
        };
        out.push((name.clone(), value));
    }
    Ok(Value::Instance {
        class: def.qualified.clone(),
        fields: out,
    })
}

fn enum_value(linked: &Linked, id: u32, index: u32) -> Result<Value, DecodeError> {
    let def = linked
        .described(id)
        .ok_or(DecodeError::UnknownTypeId { id })?;
    let TypeKind::Enum(variants) = &def.kind else {
        return Err(DecodeError::FqnMismatch {
            expected: "an enum",
            got: def.qualified.clone(),
        });
    };
    let variant = variants
        .get(index as usize)
        .ok_or(DecodeError::UnknownTypeId { id })?;
    Ok(Value::Enum {
        name: def.qualified.clone(),
        variant: variant.clone(),
    })
}

/// Reads a value in the typed form (library → host) of a described type.
#[allow(clippy::many_single_char_names)]
fn typed(
    r: &mut Reader<'_>,
    linked: &Linked,
    ty: &DescribedTy,
    depth: usize,
) -> Result<Value, DecodeError> {
    if depth > MAX_DEPTH {
        return Err(DecodeError::TooDeep);
    }
    let d = depth + 1;
    Ok(match ty {
        DescribedTy::Int => Value::Int(r.i64()?),
        DescribedTy::Float => Value::Float(r.f64()?),
        DescribedTy::Bool => Value::Bool(r.bool()?),
        DescribedTy::Null => Value::Null,
        DescribedTy::String => Value::String(r.string()?),
        DescribedTy::Bytes => Value::Bytes(r.bytes()?),
        DescribedTy::BigInt => Value::BigInt(r.bigint()?),
        DescribedTy::Literal(v) => literal_value(v),
        DescribedTy::BigIntLiteral(_) => Value::BigInt(r.bigint()?),
        DescribedTy::Class(id) => instance(r, linked, *id, &[], d)?,
        DescribedTy::Generic(id, args) => instance(r, linked, *id, args, d)?,
        // A generic class's field read without its type arguments (a
        // self-described instance): its layout is not known.
        DescribedTy::TypeParam(_) => {
            return Err(DecodeError::WrongType {
                expected: "a value of a known type",
                got: "a field of a generic class instance read without its type arguments",
            });
        }
        DescribedTy::Enum(id) => {
            let index = r.u32()?;
            enum_value(linked, *id, index)?
        }
        DescribedTy::Optional(inner) => {
            if r.bool()? {
                typed(r, linked, inner, d)?
            } else {
                Value::Null
            }
        }
        DescribedTy::List(inner) => {
            let n = r.count()?;
            let mut items = Vec::with_capacity(r.capacity(n));
            for _ in 0..n {
                items.push(typed(r, linked, inner, d)?);
            }
            Value::List(items)
        }
        DescribedTy::Map(k, v) => {
            let n = r.count()?;
            let mut entries = Vec::with_capacity(r.capacity(n));
            for _ in 0..n {
                let key = typed(r, linked, k, d)?;
                let value = typed(r, linked, v, d)?;
                entries.push((key, value));
            }
            Value::Map(entries)
        }
        DescribedTy::Tuple(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(typed(r, linked, item, d)?);
            }
            Value::Tuple(out)
        }
        DescribedTy::Union(members) => {
            let index = r.u32()?;
            let member =
                members
                    .get(index as usize)
                    .ok_or(DecodeError::InvalidUnionOptionIndex {
                        union: "union",
                        index,
                        arm_count: members.len(),
                    })?;
            typed(r, linked, member, d)?
        }
        DescribedTy::Dynamic => dynamic(r, linked, d)?,
        DescribedTy::HostValue => {
            if r.u8()? != tag::HOST_VALUE {
                return Err(DecodeError::WrongType {
                    expected: "a host value",
                    got: "another tag",
                });
            }
            Value::HostValue(HostValue::from_token(r.u64()?)?)
        }
        DescribedTy::Function { .. } => Value::Handle {
            handle: r.handle()?,
            kind: 0,
        },
        DescribedTy::Other(_) => {
            return Err(DecodeError::WrongType {
                expected: "a value that crosses as bytes",
                got: "a value that needs a handle",
            });
        }
    })
}

fn literal_value(v: &Json) -> Value {
    match v {
        Json::Bool(b) => Value::Bool(*b),
        Json::Number(n) => match n.as_i64() {
            Some(i) => Value::Int(i),
            None => Value::Float(n.as_f64().unwrap_or(f64::NAN)),
        },
        Json::String(s) => Value::String(s.clone()),
        _ => Value::Null,
    }
}

/// Writes a value in the self-describing form (host → library).
pub fn encode_dynamic(value: &Value, w: &mut Writer<'_>) {
    let linked = w.linked();
    write_dynamic(value, w, linked);
}

fn write_dynamic(value: &Value, w: &mut Writer<'_>, linked: &Linked) {
    // One level per tag; past the format's limit the writer records
    // `TooDeep` and stops descending (no stack overflow on a host value).
    if !w.enter() {
        return;
    }
    write_dynamic_inner(value, w, linked);
    w.leave();
}

fn write_dynamic_inner(value: &Value, w: &mut Writer<'_>, linked: &Linked) {
    match value {
        Value::Null => w.u8(tag::NULL),
        Value::Bool(b) => {
            w.u8(tag::BOOL);
            w.bool(*b);
        }
        Value::Int(i) => {
            w.u8(tag::INT);
            w.i64(*i);
        }
        Value::Float(f) => {
            w.u8(tag::FLOAT);
            w.f64(*f);
        }
        Value::String(s) => {
            w.u8(tag::STRING);
            w.str(s);
        }
        Value::Bytes(b) => {
            w.u8(tag::BYTES);
            w.bytes(b);
        }
        Value::BigInt(b) => {
            w.u8(tag::BIGINT);
            w.bigint(b);
        }
        Value::List(items) => {
            w.u8(tag::LIST);
            w.count(items.len());
            for item in items {
                write_dynamic(item, w, linked);
            }
        }
        Value::Map(entries) => {
            w.u8(tag::MAP);
            w.count(entries.len());
            for (k, v) in entries {
                write_dynamic(k, w, linked);
                write_dynamic(v, w, linked);
            }
        }
        Value::Tuple(items) => {
            w.u8(tag::TUPLE);
            w.count(items.len());
            for item in items {
                write_dynamic(item, w, linked);
            }
        }
        Value::Instance { class, fields } => {
            let Some((id, def)) = linked.described_by_name(class) else {
                w.record(EncodeError::WrongValue {
                    expected: format!("a class the library lists (got `{class}`)"),
                });
                return;
            };
            let TypeKind::Class(declared) = &def.kind else {
                w.record(EncodeError::WrongValue {
                    expected: format!("`{class}` to be a class"),
                });
                return;
            };
            w.u8(tag::INSTANCE);
            w.u32(id);
            for (name, ty) in declared {
                match fields.iter().find(|(n, _)| n == name) {
                    Some((_, v)) => write_typed(v, ty, w, linked),
                    None => write_typed(&Value::Null, ty, w, linked),
                }
            }
        }
        Value::Enum { name, variant } => {
            let index = linked
                .described_by_name(name)
                .and_then(|(id, def)| match &def.kind {
                    TypeKind::Enum(variants) => {
                        variants.iter().position(|v| v == variant).map(|i| (id, i))
                    }
                    _ => None,
                });
            match index {
                Some((id, i)) => {
                    w.u8(tag::ENUM);
                    w.u32(id);
                    w.count(i);
                }
                None => w.record(EncodeError::WrongValue {
                    expected: format!(
                        "a variant of an enum the library lists (got `{name}.{variant}`)"
                    ),
                }),
            }
        }
        Value::Object { class, handle } => match linked.described_by_name(class) {
            Some((id, def)) if matches!(def.kind, TypeKind::Opaque) => {
                w.u8(tag::INSTANCE);
                w.u32(id);
                w.handle(handle);
            }
            _ => w.record(EncodeError::WrongValue {
                expected: format!("an opaque class the library lists (got `{class}`)"),
            }),
        },
        Value::Handle { handle, kind } => {
            w.u8(tag::HANDLE);
            w.handle(handle);
            w.u8(*kind);
        }
        Value::HostValue(value) => value.send(w),
    }
}

fn mismatch(w: &mut Writer<'_>, ty: &DescribedTy) {
    w.record(EncodeError::WrongValue {
        expected: format!("{ty:?}"),
    });
}

/// Whether a dynamic value is the value a literal type stands for.
fn literal_matches(literal: &Json, value: &Value) -> bool {
    match (literal, value) {
        (Json::String(l), Value::String(v)) => l == v,
        (Json::Bool(l), Value::Bool(v)) => l == v,
        (Json::Number(l), Value::Int(v)) => l.as_i64() == Some(*v),
        (Json::Number(l), Value::Float(v)) => l.as_f64() == Some(*v),
        (Json::Null, Value::Null) => true,
        _ => false,
    }
}

/// Writes a dynamic value in the typed form (host → library) of a described
/// type: the fields of a tag 10 instance.
fn write_typed(value: &Value, ty: &DescribedTy, w: &mut Writer<'_>, linked: &Linked) {
    if !w.enter() {
        return;
    }
    write_typed_inner(value, ty, w, linked);
    w.leave();
}

fn write_typed_inner(value: &Value, ty: &DescribedTy, w: &mut Writer<'_>, linked: &Linked) {
    match (ty, value) {
        (DescribedTy::Int, Value::Int(i)) => w.i64(*i),
        (DescribedTy::Float, Value::Float(f)) => w.f64(*f),
        #[allow(clippy::cast_precision_loss)]
        (DescribedTy::Float, Value::Int(i)) => w.f64(*i as f64),
        (DescribedTy::Bool, Value::Bool(b)) => w.bool(*b),
        // Nothing crosses for these: the value must be the one the type says.
        (DescribedTy::Null, Value::Null) => {}
        (DescribedTy::Literal(literal), v) if literal_matches(literal, v) => {}
        (DescribedTy::String, Value::String(s)) => w.str(s),
        (DescribedTy::Bytes, Value::Bytes(b)) => w.bytes(b),
        (DescribedTy::BigInt, Value::BigInt(b)) => w.bigint(b),
        (DescribedTy::BigIntLiteral(v), Value::BigInt(b)) if b.to_string() == *v => w.bigint(b),
        (DescribedTy::HostValue, Value::HostValue(value)) => value.send(w),
        (DescribedTy::Class(id), Value::Object { class, handle })
            if linked
                .described_by_name(class)
                .is_some_and(|(found, _)| found == *id) =>
        {
            w.handle(handle);
        }
        (DescribedTy::Class(id), Value::Instance { class, fields }) => {
            // The instance must be of the declared class, not merely one
            // with a compatible layout.
            let Some((_, def)) = linked
                .described_by_name(class)
                .filter(|(found, _)| found == id)
            else {
                mismatch(w, ty);
                return;
            };
            if let TypeKind::Class(declared) = &def.kind {
                for (name, fty) in declared {
                    match fields.iter().find(|(n, _)| n == name) {
                        Some((_, v)) => write_typed(v, fty, w, linked),
                        None => write_typed(&Value::Null, fty, w, linked),
                    }
                }
            }
        }
        (DescribedTy::Enum(id), Value::Enum { name, variant })
            if linked
                .described_by_name(name)
                .is_some_and(|(found, _)| found == *id) =>
        {
            match linked.described(*id).map(|d| &d.kind) {
                Some(TypeKind::Enum(variants)) => {
                    match variants.iter().position(|v| v == variant) {
                        Some(i) => w.count(i),
                        None => mismatch(w, ty),
                    }
                }
                _ => mismatch(w, ty),
            }
        }
        (DescribedTy::Optional(_), Value::Null) => w.bool(false),
        (DescribedTy::Optional(inner), v) => {
            w.bool(true);
            write_typed(v, inner, w, linked);
        }
        (DescribedTy::List(inner), Value::List(items)) => {
            w.count(items.len());
            for item in items {
                write_typed(item, inner, w, linked);
            }
        }
        (DescribedTy::Map(k, v), Value::Map(entries)) => {
            w.count(entries.len());
            for (key, value) in entries {
                write_typed(key, k, w, linked);
                write_typed(value, v, w, linked);
            }
        }
        (DescribedTy::Tuple(items), Value::Tuple(values)) if items.len() == values.len() => {
            for (item, value) in items.iter().zip(values) {
                write_typed(value, item, w, linked);
            }
        }
        // Host → library, a union in the typed form is self-describing.
        (DescribedTy::Union(_) | DescribedTy::Dynamic, v) => write_dynamic(v, w, linked),
        _ => mismatch(w, ty),
    }
}
