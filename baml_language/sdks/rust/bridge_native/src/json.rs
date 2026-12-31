//! [`Json`](super::Json): BAML's `baml.json.json` as `serde_json::Value`
//! over flat Format v7 slots (allocating temporary list/map handles on input
//! and walking handles on output).

use std::collections::HashSet;

use num_bigint::BigInt;
use serde_json::{Map as JsonMap, Number, Value as Json};

use super::{
    DecodeError, Reader, Writer,
    codec::{EncodeDynamic, FromDynamic},
    handles::{ObjectHandle, handle_kind},
    value::{Value, decode_dynamic},
};

pub fn encode_json(value: &Json, w: &mut Writer<'_>) {
    value.encode_dynamic(w);
}

pub fn decode_json(r: &mut Reader<'_>) -> Result<Json, DecodeError> {
    let mut visiting = HashSet::new();
    decode_json_with(r, &mut visiting)
}

#[doc(hidden)]
pub fn decode_json_from_handle(obj: &ObjectHandle, kind: u8) -> Result<Json, DecodeError> {
    let mut visiting = HashSet::new();
    from_handle_with(obj, kind, &mut visiting)
}

fn decode_json_with(r: &mut Reader<'_>, visiting: &mut HashSet<u64>) -> Result<Json, DecodeError> {
    let val = decode_dynamic(r)?;
    from_value_with(val, r.linked_arc(), visiting)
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

fn from_value_with(
    value: Value,
    linked: std::sync::Arc<super::library::Linked>,
    visiting: &mut HashSet<u64>,
) -> Result<Json, DecodeError> {
    let Value::RefHandle { handle, kind, .. } = value else {
        return from_value(value);
    };
    from_handle_with(&ObjectHandle::from_parts(handle, linked), kind, visiting)
}

fn from_handle_with(
    obj: &ObjectHandle,
    kind: u8,
    visiting: &mut HashSet<u64>,
) -> Result<Json, DecodeError> {
    match kind {
        handle_kind::LIST => {
            let id = obj.id();
            if !visiting.insert(id) {
                return Err(DecodeError::NotJson { got: "cyclic list" });
            }
            let res = (|| {
                let bytes =
                    obj.list_slice_bytes(0, u64::MAX)
                        .map_err(|_| DecodeError::NotJson {
                            got: "unreadable list",
                        })?;
                super::wire::decode_batch(&bytes, obj.linked(), 1, |r, n| {
                    let mut out = Vec::with_capacity(r.capacity(n));
                    for _ in 0..n {
                        out.push(decode_json_with(r, visiting)?);
                    }
                    Ok(Json::Array(out))
                })
            })();
            visiting.remove(&id);
            res
        }
        handle_kind::MAP => {
            let id = obj.id();
            if !visiting.insert(id) {
                return Err(DecodeError::NotJson { got: "cyclic map" });
            }
            let res = (|| {
                let bytes = obj.map_entries_bytes().map_err(|_| DecodeError::NotJson {
                    got: "unreadable map",
                })?;
                super::wire::decode_batch(&bytes, obj.linked(), 2, |r, n| {
                    let mut out = JsonMap::new();
                    for _ in 0..n {
                        let k = decode_dynamic(r)?;
                        let Value::String(key) = k else {
                            return Err(DecodeError::NotJson {
                                got: "a map with a key that is not a string",
                            });
                        };
                        let v = decode_json_with(r, visiting)?;
                        out.insert(key, v);
                    }
                    Ok(Json::Object(out))
                })
            })();
            visiting.remove(&id);
            res
        }
        _ => Err(DecodeError::NotJson { got: "a handle" }),
    }
}

fn encode_number(number: &Number, w: &mut Writer<'_>) {
    if let Some(int) = number.as_i64() {
        w.slot_int(int);
        return;
    }
    if let Some(float) = number.as_f64().filter(|_| number.is_f64()) {
        w.slot_float(float);
        return;
    }
    let text = number.to_string();
    match text.parse::<BigInt>() {
        Ok(int) => w.slot_bigint(&int),
        Err(_) => w.slot_float(if text.starts_with('-') {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        }),
    }
}

fn json_exceeds_depth(val: &Json, depth: usize) -> bool {
    match val {
        Json::Array(items) => {
            depth >= super::wire::MAX_DEPTH
                || items.iter().any(|item| json_exceeds_depth(item, depth + 1))
        }
        Json::Object(entries) => {
            depth >= super::wire::MAX_DEPTH
                || entries
                    .values()
                    .any(|value| json_exceeds_depth(value, depth + 1))
        }
        _ => false,
    }
}

fn encode_json_checked(val: &Json, w: &mut Writer<'_>) {
    match val {
        Json::Null => w.slot_null(),
        Json::Bool(b) => w.slot_bool(*b),
        Json::Number(n) => encode_number(n, w),
        Json::String(s) => w.slot_string(s),
        Json::Array(items) => {
            let linked = std::sync::Arc::clone(w.linked_arc());
            let res = ObjectHandle::alloc_typed(
                &linked,
                r#"{"kind":"list","of":{"kind":"alias","qualified_name":"baml.json.json"}}"#,
                |iw| {
                    iw.count(items.len());
                    for item in items {
                        encode_json_checked(item, iw);
                    }
                },
            );
            match res {
                Ok(h) => w.slot_handle(h.handle()),
                Err(e) => w.refuse(e.to_string()),
            }
        }
        Json::Object(entries) => {
            let linked = std::sync::Arc::clone(w.linked_arc());
            let res = ObjectHandle::alloc_typed(
                &linked,
                r#"{"kind":"map","key":{"kind":"string"},"value":{"kind":"alias","qualified_name":"baml.json.json"}}"#,
                |iw| {
                    iw.count(entries.len());
                    for (key, value) in entries {
                        iw.slot_string(key);
                        encode_json_checked(value, iw);
                    }
                },
            );
            match res {
                Ok(h) => w.slot_handle(h.handle()),
                Err(e) => w.refuse(e.to_string()),
            }
        }
    }
}

impl EncodeDynamic for Json {
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        if json_exceeds_depth(self, w.depth()) {
            w.fail(super::error::EncodeError::TooDeep {
                limit: super::wire::MAX_DEPTH,
            });
            return;
        }
        encode_json_checked(self, w);
    }
}

impl FromDynamic for Json {
    fn from_dynamic(r: &mut Reader<'_>) -> Result<Option<Self>, DecodeError> {
        decode_json(r).map(Some)
    }

    fn from_resolved_handle(
        linked: std::sync::Arc<super::library::Linked>,
        handle: super::Handle,
        kind: u8,
        _rtid: u32,
        _actual: std::sync::Arc<super::realized_ty::RealizedTy>,
    ) -> Result<Self, DecodeError> {
        decode_json_from_handle(&ObjectHandle::from_parts(handle, linked), kind)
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
