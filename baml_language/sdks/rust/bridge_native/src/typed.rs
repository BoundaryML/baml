//! The typed form and the `describe` type of the Rust types every SDK uses
//! (primitives, `Option`, `Vec`, `Map`, tuples, [`Value`], [`Json`]), for
//! generic code: a type parameter `T` of a generic function or class reads
//! and writes through these impls, and `T`'s type, given to the library to
//! instantiate the function, comes from [`BamlType`]. Generated classes,
//! enums and unions implement the same traits in generated code.

use num_bigint::BigInt;
use serde_json::{Value as Json, json};

use crate::{
    DecodeError, HostValue, Map, Reader, Writer,
    codec::{BamlType, Decode, Encode},
    json::{decode_json, encode_json},
    value::{Value, decode_dynamic, encode_dynamic},
};

macro_rules! scalar {
    ($ty:ty, $kind:literal, $write:ident, $read:ident) => {
        impl Encode for $ty {
            #[inline]
            fn encode(&self, w: &mut Writer<'_>) {
                w.$write(*self);
            }
        }
        impl Decode for $ty {
            #[inline]
            fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
                r.$read()
            }
        }
        impl BamlType for $ty {
            fn baml_type() -> Json {
                json!({ "kind": $kind })
            }
        }
    };
}

scalar!(i64, "int", i64, i64);
scalar!(f64, "float", f64, f64);
scalar!(bool, "bool", bool, bool);

impl Encode for String {
    #[inline]
    fn encode(&self, w: &mut Writer<'_>) {
        w.str(self);
    }
}

impl Decode for String {
    #[inline]
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        r.string()
    }
}

impl BamlType for String {
    fn baml_type() -> Json {
        json!({ "kind": "string" })
    }
}

// `uint8array` is `Vec<u8>`; `u8` has no BAML type, so this does not overlap
// the `Vec<T>` impls.
impl Encode for Vec<u8> {
    fn encode(&self, w: &mut Writer<'_>) {
        w.bytes(self);
    }
}

impl Decode for Vec<u8> {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        r.bytes()
    }
}

impl BamlType for Vec<u8> {
    fn baml_type() -> Json {
        json!({ "kind": "bytes" })
    }
}

impl Encode for BigInt {
    fn encode(&self, w: &mut Writer<'_>) {
        w.bigint(self);
    }
}

impl Decode for BigInt {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        r.bigint()
    }
}

impl BamlType for BigInt {
    fn baml_type() -> Json {
        json!({ "kind": "bigint" })
    }
}

/// `null`.
impl Encode for () {
    fn encode(&self, _w: &mut Writer<'_>) {}
}

impl Decode for () {
    fn decode(_r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(())
    }
}

impl BamlType for () {
    fn baml_type() -> Json {
        json!({ "kind": "null" })
    }
}

/// `unknown`: self-describing in the typed form too.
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

/// `json` as the library describes it: one level unrolled, `unknown` at
/// the self-references (the library takes the same type back).
impl BamlType for Json {
    fn baml_type() -> Json {
        json!({
            "kind": "optional",
            "of": {
                "kind": "union",
                "members": [
                    { "kind": "bool" },
                    { "kind": "int" },
                    { "kind": "bigint" },
                    { "kind": "float" },
                    { "kind": "string" },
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

/// `T?`: a presence byte, then `T`. (A `T` that is itself nullable, `json`
/// or a nullable union, is one optional: the library folds the two.)
/// A `T` that writes its own presence byte (`T::NULLABLE`) is the same one
/// optional: `Some(v)` is `v`'s bytes, and a null `v` reads back as `None`.
impl<T: Encode> Encode for Option<T> {
    const NULLABLE: bool = true;
    fn encode(&self, w: &mut Writer<'_>) {
        match self {
            Some(value) if T::NULLABLE => value.encode(w),
            Some(value) => {
                w.bool(true);
                value.encode(w);
            }
            None => w.bool(false),
        }
    }
}

impl<T: Decode> Decode for Option<T> {
    const NULLABLE: bool = true;
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let start = r.position();
        if !r.bool()? {
            return Ok(None);
        }
        if T::NULLABLE {
            // The presence byte is `T`'s own.
            r.seek(start);
        }
        T::decode(r).map(Some)
    }
}

impl<T: BamlType> BamlType for Option<T> {
    fn baml_type() -> Json {
        json!({ "kind": "optional", "of": T::baml_type() })
    }
}

impl<T: Encode> Encode for Vec<T> {
    fn encode(&self, w: &mut Writer<'_>) {
        w.count(self.len());
        for item in self {
            item.encode(w);
        }
    }
}

impl<T: Decode> Decode for Vec<T> {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let n = r.count()?;
        let mut items = Vec::with_capacity(r.capacity(n));
        for _ in 0..n {
            items.push(T::decode(r)?);
        }
        Ok(items)
    }
}

impl<T: BamlType> BamlType for Vec<T> {
    fn baml_type() -> Json {
        json!({ "kind": "list", "of": T::baml_type() })
    }
}

impl<V: Encode> Encode for Map<String, V> {
    fn encode(&self, w: &mut Writer<'_>) {
        w.count(self.len());
        for (key, value) in self {
            w.str(key);
            value.encode(w);
        }
    }
}

impl<V: Decode> Decode for Map<String, V> {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let n = r.count()?;
        let mut map = Map::with_capacity(r.capacity(n));
        for _ in 0..n {
            let key = r.string()?;
            let value = V::decode(r)?;
            map.insert(key, value);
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
        impl<$($t: Encode),+> Encode for ($($t,)+) {
            fn encode(&self, w: &mut Writer<'_>) {
                $(self.$i.encode(w);)+
            }
        }
        impl<$($t: Decode),+> Decode for ($($t,)+) {
            fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
                Ok(($($t::decode(r)?,)+))
            }
        }
        impl<$($t: BamlType),+> BamlType for ($($t,)+) {
            fn baml_type() -> Json {
                json!({ "kind": "tuple", "items": [$($t::baml_type()),+] })
            }
        }
    };
}

tuple!(A 0);
tuple!(A 0, B 1);
tuple!(A 0, B 1, C 2);
tuple!(A 0, B 1, C 2, D 3);
tuple!(A 0, B 1, C 2, D 3, E 4);
tuple!(A 0, B 1, C 2, D 3, E 4, F 5);
tuple!(A 0, B 1, C 2, D 3, E 4, F 5, G 6);
tuple!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7);

/// A union type from its members' types (the library flattens nested unions
/// and optionals itself).
#[doc(hidden)]
pub fn union_type(members: Vec<Json>) -> Json {
    let mut out = serde_json::Map::new();
    out.insert("kind".into(), Json::from("union"));
    out.insert("members".into(), Json::Array(members));
    Json::Object(out)
}

/// A class or enum of the program, by qualified name, with its type
/// arguments when it is generic.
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

/// A literal type.
#[doc(hidden)]
pub fn literal_type(value: Json) -> Json {
    let mut out = serde_json::Map::new();
    out.insert("kind".into(), Json::from("literal"));
    out.insert("value".into(), value);
    Json::Object(out)
}

/// Why a generic union of the SDK cannot be sent or read with these arm
/// types, if it cannot. Its member indexes were fixed when it was generated,
/// one per arm; they stay right while every arm is one member of the
/// library's flat list. An arm instantiated as a union, an optional, `null`
/// or `unknown` (which the library flattens or merges), or two arms of the
/// same type (the library keeps one), would shift them: such a value is
/// refused instead of being read with the wrong index.
#[doc(hidden)]
pub fn generic_union_refusal(union: &str, members: &[Json]) -> Option<String> {
    for (i, member) in members.iter().enumerate() {
        let kind = member["kind"].as_str().unwrap_or("");
        if matches!(kind, "union" | "optional" | "null" | "unknown") {
            return Some(format!(
                "the generic union `{union}` cannot carry this instantiation: its arm {i} is \
                 `{member}`, which is not one member of the union"
            ));
        }
        if members[..i].contains(member) {
            return Some(format!(
                "the generic union `{union}` cannot carry this instantiation: two of its arms \
                 are `{member}`"
            ));
        }
    }
    None
}
