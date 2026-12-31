//! Flat Format v7 `Encode` / `Decode` / `BamlType` implementations for inline
//! leaf and scalar Rust types (`i64`, `f64`, `bool`, `String`, `Vec<u8>`,
//! `BigInt`, `()`, `Option<T>`, `Value`, `Json`, `HostValue`, `Infallible`).
//!
//! Composite heap objects (`ListRef`, `MapRef`, `TupleRef`, `FutureRef`,
//! `FnRef`, and generated classes) implement these traits on their handle types
//! directly — no plain `Vec` / `Map` / tuple auto-allocation occurs on encode.

use std::convert::Infallible;

use num_bigint::BigInt;
use serde_json::{Value as Json, json};

use super::{
    DecodeError, HostValue, Reader, Writer,
    codec::{BamlType, Decode, Encode},
    json::{decode_json, encode_json},
    tag,
    value::{Value, decode_dynamic, encode_dynamic},
};

impl Encode for i64 {
    #[inline]
    fn encode(&self, w: &mut Writer<'_>) {
        w.slot_int(*self);
    }
}
impl Decode for i64 {
    #[inline]
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        match r.u8()? {
            tag::INT => r.i64(),
            _ => Err(DecodeError::WrongType {
                expected: "int",
                got: "another tag",
            }),
        }
    }
}
impl BamlType for i64 {
    fn baml_type() -> Json {
        json!({ "kind": "int" })
    }
}

impl Encode for f64 {
    #[inline]
    fn encode(&self, w: &mut Writer<'_>) {
        w.slot_float(*self);
    }
}
impl Decode for f64 {
    #[inline]
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        match r.u8()? {
            tag::FLOAT => r.f64(),
            #[allow(clippy::cast_precision_loss)]
            tag::INT => Ok(r.i64()? as f64),
            _ => Err(DecodeError::WrongType {
                expected: "float",
                got: "another tag",
            }),
        }
    }
}
impl BamlType for f64 {
    fn baml_type() -> Json {
        json!({ "kind": "float" })
    }
}

impl Encode for bool {
    #[inline]
    fn encode(&self, w: &mut Writer<'_>) {
        w.slot_bool(*self);
    }
}
impl Decode for bool {
    #[inline]
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        match r.u8()? {
            tag::BOOL => r.bool(),
            _ => Err(DecodeError::WrongType {
                expected: "bool",
                got: "another tag",
            }),
        }
    }
}
impl BamlType for bool {
    fn baml_type() -> Json {
        json!({ "kind": "bool" })
    }
}

impl Encode for String {
    #[inline]
    fn encode(&self, w: &mut Writer<'_>) {
        w.slot_string(self);
    }
}
impl Decode for String {
    #[inline]
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        match r.u8()? {
            tag::STRING => r.string(),
            _ => Err(DecodeError::WrongType {
                expected: "string",
                got: "another tag",
            }),
        }
    }
}
impl BamlType for String {
    fn baml_type() -> Json {
        json!({ "kind": "string" })
    }
}

impl Encode for Vec<u8> {
    #[inline]
    fn encode(&self, w: &mut Writer<'_>) {
        w.slot_bytes(self);
    }
}
impl Decode for Vec<u8> {
    #[inline]
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        match r.u8()? {
            tag::BYTES => r.bytes(),
            _ => Err(DecodeError::WrongType {
                expected: "bytes",
                got: "another tag",
            }),
        }
    }
}
impl BamlType for Vec<u8> {
    fn baml_type() -> Json {
        json!({ "kind": "bytes" })
    }
}

impl Encode for BigInt {
    #[inline]
    fn encode(&self, w: &mut Writer<'_>) {
        w.slot_bigint(self);
    }
}
impl Decode for BigInt {
    #[inline]
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        match r.u8()? {
            tag::BIGINT => r.bigint(),
            tag::INT => Ok(BigInt::from(r.i64()?)),
            _ => Err(DecodeError::WrongType {
                expected: "bigint",
                got: "another tag",
            }),
        }
    }
}
impl BamlType for BigInt {
    fn baml_type() -> Json {
        json!({ "kind": "bigint" })
    }
}

impl Encode for () {
    #[inline]
    fn encode(&self, w: &mut Writer<'_>) {
        w.slot_null();
    }
}
impl Decode for () {
    #[inline]
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        match r.u8()? {
            tag::NULL => Ok(()),
            _ => Err(DecodeError::WrongType {
                expected: "null",
                got: "another tag",
            }),
        }
    }
}
impl BamlType for () {
    fn baml_type() -> Json {
        json!({ "kind": "null" })
    }
}

impl BamlType for Infallible {
    fn baml_type() -> Json {
        json!({ "kind": "never" })
    }
}

impl Encode for Value {
    fn encode(&self, w: &mut Writer<'_>) {
        encode_dynamic(self, w);
    }
}
impl Decode for Value {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        decode_dynamic(r)
    }
}
impl BamlType for Value {
    fn baml_type() -> Json {
        json!({ "kind": "unknown" })
    }
}

impl Encode for Json {
    const NULLABLE: bool = true;
    fn encode(&self, w: &mut Writer<'_>) {
        encode_json(self, w);
    }
}
impl Decode for Json {
    const NULLABLE: bool = true;
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        decode_json(r)
    }
}
impl BamlType for Json {
    fn baml_type() -> Json {
        json!({
            "kind": "optional",
            "of": {
                "kind": "union",
                "members": [
                    { "kind": "bool" },
                    { "kind": "int" },
                    { "kind": "float" },
                    { "kind": "string" },
                    { "kind": "bigint" },
                    { "kind": "list", "of": { "kind": "unknown" } },
                    { "kind": "map", "key": { "kind": "string" }, "value": { "kind": "unknown" } },
                ],
            },
        })
    }
}

impl BamlType for HostValue {
    fn baml_type() -> Json {
        json!({ "kind": "host_value" })
    }
}

impl<T: Encode> Encode for Option<T> {
    const NULLABLE: bool = true;
    fn encode(&self, w: &mut Writer<'_>) {
        match self {
            Some(value) => value.encode(w),
            None => w.slot_null(),
        }
    }
}
impl<T: Decode> Decode for Option<T> {
    const NULLABLE: bool = true;
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let start = r.position();
        if r.u8()? == tag::NULL {
            return Ok(None);
        }
        r.seek(start);
        T::decode(r).map(Some)
    }
}
impl<T: BamlType> BamlType for Option<T> {
    fn baml_type() -> Json {
        json!({ "kind": "optional", "of": T::baml_type() })
    }
}

impl<T: BamlType> BamlType for Box<T> {
    fn baml_type() -> Json {
        T::baml_type()
    }
}

#[doc(hidden)]
pub fn union_type(members: Vec<Json>) -> Json {
    let mut out = serde_json::Map::new();
    out.insert("kind".into(), Json::from("union"));
    out.insert("members".into(), Json::Array(members));
    Json::Object(out)
}

#[doc(hidden)]
pub fn named_type(kind: &str, qualified: &str, args: Vec<Json>) -> Json {
    let mut out = serde_json::Map::new();
    out.insert("kind".into(), Json::from(kind));
    out.insert("qualified_name".into(), Json::from(qualified));
    if !args.is_empty() {
        out.insert("args".into(), Json::Array(args));
    }
    Json::Object(out)
}

#[doc(hidden)]
pub fn literal_type(value: Json) -> Json {
    let mut out = serde_json::Map::new();
    out.insert("kind".into(), Json::from("literal"));
    out.insert("value".into(), value);
    Json::Object(out)
}
