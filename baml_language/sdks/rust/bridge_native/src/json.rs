//! [`Json`](super::Json): BAML's `baml.json.json` as `serde_json::Value`,
//! with today's rules (`bridge_rust/src/json.rs`):
//!
//! - Integers: every `i64` crosses as a BAML `int`; a wider integer (a
//!   `u64` past `i64::MAX`, or an `arbitrary_precision` number) as a
//!   `bigint`. A `bigint` decodes when it fits `i64` or `u64`.
//! - Floats: an integral float stays a float.
//! - Decoding fails with [`DecodeError::NotJson`] on a `bigint` outside
//!   `i64`/`u64`, a non-finite float, or a value that is not JSON at all (a
//!   class, enum, tuple, bytes, handle or host value).
//!
//! The library describes a `json` position one level unrolled:
//! `optional(union[bool, int, float, string, bigint, list<unknown>,
//! map<string, unknown>])` (the alias's members in the canonical order, its
//! self-references as `unknown`). So the typed form is a presence byte,
//! then, host → library, the value self-described (a union is
//! self-describing that way), and, library → host, the member index and the
//! member's typed form, list elements and map values self-described.

use num_bigint::BigInt;
use serde_json::{Map as JsonMap, Number, Value as Json};

use super::{
    DecodeError, Reader, Writer,
    codec::{EncodeDynamic, FromDynamic},
    tag,
    value::{Value, decode_dynamic},
};

/// The flat members of a `json` position, numbered in the library's
/// canonical order (by kind: bool, int, float, string, bigint, list, map).
const MEMBER_BOOL: u32 = 0;
const MEMBER_INT: u32 = 1;
const MEMBER_FLOAT: u32 = 2;
const MEMBER_STRING: u32 = 3;
const MEMBER_BIGINT: u32 = 4;
const MEMBER_LIST: u32 = 5;
const MEMBER_MAP: u32 = 6;

/// The typed form of a `json` position, host → library.
pub fn encode_json(value: &Json, w: &mut Writer<'_>) {
    if value.is_null() {
        w.bool(false);
    } else {
        w.bool(true);
        value.encode_dynamic(w);
    }
}

/// The typed form of a `json` position, library → host.
pub fn decode_json(r: &mut Reader<'_>) -> Result<Json, DecodeError> {
    if !r.bool()? {
        return Ok(Json::Null);
    }
    let index = r.u32()?;
    member(index, r)
}

/// Member `index` of a `json` position's flat members, in its typed form.
fn member(index: u32, r: &mut Reader<'_>) -> Result<Json, DecodeError> {
    match index {
        MEMBER_BOOL => Ok(Json::Bool(r.bool()?)),
        MEMBER_INT => Ok(Json::Number(r.i64()?.into())),
        MEMBER_BIGINT => bigint(&r.bigint()?),
        MEMBER_FLOAT => float(r.f64()?),
        MEMBER_STRING => Ok(Json::String(r.string()?)),
        MEMBER_LIST => {
            let n = r.count()?;
            let mut items = Vec::with_capacity(r.capacity(n));
            for _ in 0..n {
                items.push(from_value(decode_dynamic(r)?)?);
            }
            Ok(Json::Array(items))
        }
        MEMBER_MAP => {
            let n = r.count()?;
            let mut map = JsonMap::new();
            for _ in 0..n {
                let key = r.string()?;
                map.insert(key, from_value(decode_dynamic(r)?)?);
            }
            Ok(Json::Object(map))
        }
        index => Err(DecodeError::InvalidUnionOptionIndex {
            union: "baml.json.json",
            index,
            arm_count: 7,
        }),
    }
}

fn bigint(int: &BigInt) -> Result<Json, DecodeError> {
    match (i64::try_from(int), u64::try_from(int)) {
        (Ok(int), _) => Ok(Json::Number(int.into())),
        (_, Ok(int)) => Ok(Json::Number(int.into())),
        _ => Err(DecodeError::NotJson {
            got: "an integer outside the i64/u64 range",
        }),
    }
}

fn float(value: f64) -> Result<Json, DecodeError> {
    Number::from_f64(value)
        .map(Json::Number)
        .ok_or(DecodeError::NotJson {
            got: "a non-finite float",
        })
}

/// A decoded self-describing value as JSON.
pub(crate) fn from_value(value: Value) -> Result<Json, DecodeError> {
    let not_json = |got| Err(DecodeError::NotJson { got });
    match value {
        Value::Null => Ok(Json::Null),
        Value::Bool(b) => Ok(Json::Bool(b)),
        Value::Int(i) => Ok(Json::Number(i.into())),
        Value::BigInt(int) => bigint(&int),
        Value::Float(f) => float(f),
        Value::String(s) => Ok(Json::String(s)),
        Value::List(items) => items
            .into_iter()
            .map(from_value)
            .collect::<Result<_, _>>()
            .map(Json::Array),
        Value::Map(entries) => {
            let mut map = JsonMap::new();
            for (key, value) in entries {
                let Value::String(key) = key else {
                    return not_json("a map with a key that is not a string");
                };
                map.insert(key, from_value(value)?);
            }
            Ok(Json::Object(map))
        }
        Value::Bytes(_) => not_json("bytes"),
        Value::Tuple(_) => not_json("a tuple"),
        Value::Instance { .. } => not_json("a class instance"),
        Value::Enum { .. } => not_json("an enum value"),
        Value::Object { .. } | Value::Handle { .. } | Value::RefHandle { .. } => {
            not_json("a handle")
        }
        Value::HostValue(_) => not_json("a host value"),
    }
}

fn encode_number(number: &Number, w: &mut Writer<'_>) {
    if let Some(int) = number.as_i64() {
        w.u8(tag::INT);
        w.i64(int);
        return;
    }
    // `as_f64` also rounds integers, so ask what the number *is*.
    if let Some(float) = number.as_f64().filter(|_| number.is_f64()) {
        w.u8(tag::FLOAT);
        w.f64(float);
        return;
    }
    let text = number.to_string();
    match text.parse::<BigInt>() {
        Ok(int) => {
            w.u8(tag::BIGINT);
            w.bigint(&int);
        }
        // Only an `arbitrary_precision` number beyond `f64`'s range.
        Err(_) => {
            w.u8(tag::FLOAT);
            w.f64(if text.starts_with('-') {
                f64::NEG_INFINITY
            } else {
                f64::INFINITY
            });
        }
    }
}

impl EncodeDynamic for Json {
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        match self {
            Json::Null => w.u8(tag::NULL),
            Json::Bool(b) => {
                w.u8(tag::BOOL);
                w.bool(*b);
            }
            Json::Number(n) => encode_number(n, w),
            Json::String(s) => {
                w.u8(tag::STRING);
                w.str(s);
            }
            Json::Array(items) => {
                if !w.enter() {
                    return;
                }
                w.u8(tag::LIST);
                w.count(items.len());
                for item in items {
                    item.encode_dynamic(w);
                }
                w.leave();
            }
            Json::Object(entries) => {
                if !w.enter() {
                    return;
                }
                w.u8(tag::MAP);
                w.count(entries.len());
                for (key, value) in entries {
                    w.u8(tag::STRING);
                    w.str(key);
                    value.encode_dynamic(w);
                }
                w.leave();
            }
        }
    }
}

/// A value that is not JSON fails with [`DecodeError::NotJson`] rather than
/// `Ok(None)`: `json` takes every JSON value, so nothing else could read it.
///
/// `json` is a union at its site, so the library may name the member (tag
/// 16: the index in the site's flat members, then the member's typed form)
/// where the value is self-described: a callback's argument, a function
/// value's result, a thrown value.
impl FromDynamic for Json {
    fn from_dynamic(r: &mut Reader<'_>) -> Result<Option<Self>, DecodeError> {
        let start = r.position();
        if r.u8()? == tag::MEMBER {
            let index = r.u32()?;
            return member(index, r).map(Some);
        }
        r.seek(start);
        from_value(decode_dynamic(r)?).map(Some)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn values_that_are_not_json_are_refused() {
        for (value, got) in [
            (Value::Bytes(vec![1]), "bytes"),
            (Value::Tuple(vec![]), "a tuple"),
            (
                Value::Map(vec![(Value::Int(1), Value::Null)]),
                "a map with a key that is not a string",
            ),
            (Value::Float(f64::NAN), "a non-finite float"),
            (
                Value::BigInt(BigInt::from(u64::MAX) * 2),
                "an integer outside the i64/u64 range",
            ),
        ] {
            assert_eq!(
                from_value(Value::List(vec![value])),
                Err(DecodeError::NotJson { got })
            );
        }
    }

    #[test]
    fn integers_keep_their_width() {
        assert_eq!(
            from_value(Value::BigInt(BigInt::from(u64::MAX))),
            Ok(json!(u64::MAX))
        );
        assert_eq!(from_value(Value::Int(i64::MIN)), Ok(json!(i64::MIN)));
        assert!(from_value(Value::Float(2.0)).unwrap().is_f64());
    }
}
