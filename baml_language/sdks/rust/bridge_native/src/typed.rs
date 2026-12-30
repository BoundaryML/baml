//! Flat Format v7 `Encode` / `Decode` / `BamlType` implementations for standard
//! Rust types (`i64`, `f64`, `bool`, `String`, `Vec<u8>`, `BigInt`, `()`,
//! `Option<T>`, `Vec<T>`, `Map<String, V>`, tuples, `Value`, `Json`).
//!
//! No composite values cross the wire: containers allocate temporary handles
//! on `bex2_heap` via `Writer::alloc_temp_typed` and read back via flat bulk
//! ops (`list_slice`, `map_entries`, `tuple_elements`, `string_read_utf8`, etc.).

use num_bigint::BigInt;
use serde_json::{Value as Json, json};

use super::{
    DecodeError, HostValue, Map, Reader, Writer,
    codec::{BamlType, Decode, Encode},
    handles::{ObjectHandle, handle_kind, read_ref_handle_dynamic},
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
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let start = r.position();
        match r.u8()? {
            tag::STRING => r.string(),
            tag::REF_HANDLE => {
                r.seek(start);
                let (h, _) = read_ref_handle_dynamic(r, handle_kind::STRING)?;
                h.read_string_utf8().map_err(|_| DecodeError::WrongType {
                    expected: "string",
                    got: "unreadable string handle",
                })
            }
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
    fn encode(&self, w: &mut Writer<'_>) {
        w.slot_bytes(self);
    }
}
impl Decode for Vec<u8> {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let start = r.position();
        match r.u8()? {
            tag::BYTES => r.bytes(),
            tag::REF_HANDLE => {
                r.seek(start);
                let (h, _) = read_ref_handle_dynamic(r, handle_kind::BYTES)?;
                h.read_bytes_all().map_err(|_| DecodeError::WrongType {
                    expected: "bytes",
                    got: "unreadable bytes handle",
                })
            }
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
    fn encode(&self, w: &mut Writer<'_>) {
        w.slot_bigint(self);
    }
}
impl Decode for BigInt {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let start = r.position();
        match r.u8()? {
            tag::BIGINT => r.bigint(),
            tag::INT => Ok(BigInt::from(r.i64()?)),
            tag::REF_HANDLE => {
                r.seek(start);
                let (h, _) = read_ref_handle_dynamic(r, handle_kind::BIGINT)?;
                h.read_bigint().map_err(|_| DecodeError::WrongType {
                    expected: "bigint",
                    got: "unreadable bigint handle",
                })
            }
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
    fn encode(&self, w: &mut Writer<'_>) {
        w.slot_null();
    }
}
impl Decode for () {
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

impl<T: Encode + BamlType> Encode for Vec<T> {
    fn encode(&self, w: &mut Writer<'_>) {
        let tj = json!({ "kind": "list", "of": T::baml_type() }).to_string();
        w.alloc_temp_typed(&tj, |w| {
            w.count(self.len());
            for item in self {
                item.encode(w);
            }
        });
    }
}
impl<T: Decode> Decode for Vec<T> {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let (h, _) = read_ref_handle_dynamic(r, handle_kind::LIST)?;
        let bytes = h
            .list_slice_bytes(0, u64::MAX)
            .map_err(|_| DecodeError::WrongType {
                expected: "list",
                got: "unreadable list handle",
            })?;
        let mut ir = Reader::new(&bytes, h.linked());
        let n = ir.count()?;
        let mut out = Vec::with_capacity(ir.capacity(n));
        for _ in 0..n {
            out.push(T::decode(&mut ir)?);
        }
        Ok(out)
    }
}
impl<T: BamlType> BamlType for Vec<T> {
    fn baml_type() -> Json {
        json!({ "kind": "list", "of": T::baml_type() })
    }
}

impl<V: Encode + BamlType> Encode for Map<String, V> {
    fn encode(&self, w: &mut Writer<'_>) {
        let tj = json!({
            "kind": "map",
            "key": { "kind": "string" },
            "value": V::baml_type(),
        })
        .to_string();
        w.alloc_temp_typed(&tj, |w| {
            w.count(self.len());
            for (k, v) in self {
                w.slot_string(k);
                v.encode(w);
            }
        });
    }
}
impl<V: Decode> Decode for Map<String, V> {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let (h, _) = read_ref_handle_dynamic(r, handle_kind::MAP)?;
        let bytes = h.map_entries_bytes().map_err(|_| DecodeError::WrongType {
            expected: "map",
            got: "unreadable map handle",
        })?;
        let mut ir = Reader::new(&bytes, h.linked());
        let n = ir.count()?;
        let mut map = Map::with_capacity(ir.capacity(n));
        for _ in 0..n {
            let k = String::decode(&mut ir)?;
            let v = V::decode(&mut ir)?;
            map.insert(k, v);
        }
        Ok(map)
    }
}
impl<V: BamlType> BamlType for Map<String, V> {
    fn baml_type() -> Json {
        json!({ "kind": "map", "key": { "kind": "string" }, "value": V::baml_type() })
    }
}

impl<T: BamlType> BamlType for Box<T> {
    fn baml_type() -> Json {
        T::baml_type()
    }
}

macro_rules! tuple {
    ($($t:ident $i:tt),+) => {
        impl<$($t: Encode + BamlType),+> Encode for ($($t,)+) {
            fn encode(&self, w: &mut Writer<'_>) {
                const ARITY: usize = [$($i),+].len();
                let tj = json!({ "kind": "tuple", "items": [$($t::baml_type()),+] }).to_string();
                w.alloc_temp_typed(&tj, |w| {
                    w.count(ARITY);
                    $(self.$i.encode(w);)+
                });
            }
        }
        impl<$($t: Decode),+> Decode for ($($t,)+) {
            fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
                const ARITY: usize = [$($i),+].len();
                let (h, _) = read_ref_handle_dynamic(r, handle_kind::TUPLE)?;
                let bytes = h.tuple_elements_bytes().map_err(|_| DecodeError::WrongType {
                    expected: "tuple",
                    got: "unreadable tuple handle",
                })?;
                let mut ir = Reader::new(&bytes, h.linked());
                if ir.count()? != ARITY {
                    return Err(DecodeError::WrongType {
                        expected: "matching tuple arity",
                        got: "different tuple arity",
                    });
                }
                Ok(($($t::decode(&mut ir)?,)+))
            }
        }
        impl<$($t: BamlType),+> BamlType for ($($t,)+) {
            fn baml_type() -> Json {
                json!({ "kind": "tuple", "items": [$($t::baml_type()),+] })
            }
        }
    };
}

macro_rules! tuples {
    (@step [$($acc_t:ident $acc_i:tt),*]) => {};
    (@step [$($acc_t:ident $acc_i:tt),*] $head_t:ident $head_i:tt $(, $rest_t:ident $rest_i:tt)*) => {
        tuple!($($acc_t $acc_i,)* $head_t $head_i);
        tuples!(@step [$($acc_t $acc_i,)* $head_t $head_i] $($rest_t $rest_i),*);
    };
    ($($t:ident $i:tt),+ $(,)?) => {
        tuples!(@step [] $($t $i),+);
    };
}

tuples!(
    T0 0, T1 1, T2 2, T3 3, T4 4, T5 5, T6 6, T7 7,
    T8 8, T9 9, T10 10, T11 11, T12 12, T13 13, T14 14, T15 15,
    T16 16, T17 17, T18 18, T19 19, T20 20, T21 21, T22 22, T23 23,
    T24 24, T25 25, T26 26, T27 27, T28 28, T29 29, T30 30, T31 31,
);

/// Helper: decodes a `REF_HANDLE` for an instance and reads its fields via `instance_fields`.
#[doc(hidden)]
pub fn decode_instance_handle<V>(
    r: &mut Reader<'_>,
    expected_sdk_type: usize,
    expected_qualified: &'static str,
    decode_fields: impl FnOnce(&mut Reader<'_>) -> Result<V, DecodeError>,
) -> Result<V, DecodeError> {
    let h: ObjectHandle =
        super::handles::read_ref_instance_dynamic(r, expected_sdk_type, expected_qualified)?;
    let tid = h.linked().type_id(expected_sdk_type).unwrap_or(u32::MAX);
    let bytes = h
        .instance_fields_bytes(tid)
        .map_err(|_| DecodeError::WrongType {
            expected: expected_qualified,
            got: "unreadable instance handle",
        })?;
    let mut ir = Reader::new(&bytes, h.linked());
    let _count = ir.count()?;
    decode_fields(&mut ir)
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
