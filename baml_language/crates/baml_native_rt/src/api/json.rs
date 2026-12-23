//! `json` values.

use super::{
    Array, BamlStr, BigInt, Decode, Depth, Expected, IntoBaml, Map, ReadOwned, Ref, Roots, Str,
    refs::map_get, values::is_string,
};
use crate::__glue::{self, ObjectLayout, RawVal};

/// A `json` value to return. A `json` argument arrives as a [`Ref`] instead.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Json {
    #[default]
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    BigInt(BigInt),
    String(BamlStr),
    List(Vec<Json>),
    /// In the order the keys were added. The last of two equal keys wins.
    Map(Vec<(BamlStr, Json)>),
}

/// What a `json` value is, read in place.
#[derive(Debug, Clone)]
pub enum JsonRef<'a> {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    BigInt(BigInt),
    String(Ref<'a, Str>),
    List(Ref<'a, Array<Json>>),
    Map(Ref<'a, Map<Str, Json>>),
}

impl<'a> Ref<'a, Json> {
    pub fn kind(self) -> JsonRef<'a> {
        let raw = self.raw;
        if raw.is_null() {
            return JsonRef::Null;
        }
        if let Some(value) = raw.as_boolean() {
            return JsonRef::Bool(value);
        }
        if let Some(value) = raw.as_int() {
            return JsonRef::Int(value);
        }
        if let Some(value) = raw.as_float() {
            return JsonRef::Float(value);
        }
        // SAFETY: The value is live until `'a` ends, and its layout is checked.
        unsafe {
            match __glue::value_layout(raw) {
                _ if is_string(raw) => JsonRef::String(Ref::new(raw)),
                Some(ObjectLayout::BigInt) => JsonRef::BigInt(BigInt::decode((), raw)),
                Some(ObjectLayout::Array) => JsonRef::List(Ref::new(raw)),
                Some(ObjectLayout::Map) => JsonRef::Map(Ref::new(raw)),
                other => panic!("a `json` value cannot be {other:?}"),
            }
        }
    }

    /// The value of `key`, or `None` if this is not a map or does not have it.
    pub fn get(self, key: &str) -> Option<Self> {
        let JsonRef::Map(map) = self.kind() else {
            return None;
        };
        // SAFETY: The map and what is in it are live until `'a` ends.
        unsafe { map_get(map.raw, key).map(|value| Ref::new(value)) }
    }

    /// The number of items in a list or entries in a map, and 0 for others.
    pub fn len(self) -> usize {
        match self.kind() {
            JsonRef::List(list) => list.len(),
            JsonRef::Map(map) => map.len(),
            _ => 0,
        }
    }

    pub fn is_empty(self) -> bool {
        self.len() == 0
    }
}

unsafe impl IntoBaml<Self> for Json {
    unsafe fn encode(self, roots: Roots, expected: Expected) -> RawVal {
        unsafe {
            match self {
                Self::Null => RawVal::NULL,
                Self::Bool(value) => RawVal::boolean(value),
                Self::Int(value) => RawVal::int(value),
                Self::Float(value) => RawVal::float(value),
                Self::BigInt(value) => value.encode(roots, expected),
                Self::String(value) => value.encode(roots, expected),
                Self::List(items) => IntoBaml::<Array<Self>>::encode(items, roots, expected),
                Self::Map(entries) => IntoBaml::<Map<Str, Self>>::encode(entries, roots, expected),
            }
        }
    }
}

unsafe impl ReadOwned<Self> for Json {
    unsafe fn read(raw: RawVal, depth: Depth) -> Self {
        unsafe {
            match Ref::<Self>::new(raw).kind() {
                JsonRef::Null => Self::Null,
                JsonRef::Bool(value) => Self::Bool(value),
                JsonRef::Int(value) => Self::Int(value),
                JsonRef::Float(value) => Self::Float(value),
                JsonRef::BigInt(value) => Self::BigInt(value),
                JsonRef::String(value) => Self::String(value.keep()),
                JsonRef::List(list) => Self::List(ReadOwned::<Array<Self>>::read(list.raw, depth)),
                JsonRef::Map(map) => Self::Map(ReadOwned::<Map<Str, Self>>::read(map.raw, depth)),
            }
        }
    }
}

#[cfg(feature = "serde")]
mod serialize {
    use std::fmt;

    use serde::{
        Deserialize, Deserializer, Serialize, Serializer,
        de::{MapAccess, SeqAccess, Visitor},
        ser::Error as _,
    };

    use super::{BamlStr, Json};

    /// The key of the map that `serde_json` gives instead of a number when its
    /// feature `arbitrary_precision` is on.
    const SERDE_JSON_NUMBER: &str = "$serde_json::private::Number";

    fn parse_number<E: serde::de::Error>(text: &str) -> Result<Json, E> {
        if let Ok(number) = text.parse::<i128>() {
            return Ok(
                i64::try_from(number).map_or_else(|_| Json::BigInt(number.into()), Json::Int)
            );
        }
        if !text.contains(['.', 'e', 'E']) {
            return Err(E::custom("the number does not fit in 128 bits"));
        }
        text.parse().map(Json::Float).map_err(E::custom)
    }

    impl Serialize for Json {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            match self {
                Self::Null => serializer.serialize_unit(),
                Self::Bool(value) => serializer.serialize_bool(*value),
                Self::Int(value) => serializer.serialize_i64(*value),
                Self::Float(value) => serializer.serialize_f64(*value),
                Self::BigInt(value) => match value.to_i128() {
                    Some(value) => serializer.serialize_i128(value),
                    None => Err(S::Error::custom("the bigint does not fit in 128 bits")),
                },
                Self::String(value) => serializer.serialize_str(value),
                Self::List(items) => serializer.collect_seq(items),
                Self::Map(entries) => {
                    serializer.collect_map(entries.iter().map(|(key, value)| (&**key, value)))
                }
            }
        }
    }

    impl<'de> Deserialize<'de> for Json {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            deserializer.deserialize_any(JsonVisitor)
        }
    }

    struct JsonVisitor;

    impl<'de> Visitor<'de> for JsonVisitor {
        type Value = Json;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a json value")
        }

        fn visit_unit<E>(self) -> Result<Json, E> {
            Ok(Json::Null)
        }

        fn visit_none<E>(self) -> Result<Json, E> {
            Ok(Json::Null)
        }

        fn visit_some<D: Deserializer<'de>>(self, deserializer: D) -> Result<Json, D::Error> {
            Json::deserialize(deserializer)
        }

        fn visit_bool<E>(self, value: bool) -> Result<Json, E> {
            Ok(Json::Bool(value))
        }

        fn visit_i64<E>(self, value: i64) -> Result<Json, E> {
            Ok(Json::Int(value))
        }

        fn visit_i128<E>(self, value: i128) -> Result<Json, E> {
            Ok(i64::try_from(value).map_or_else(|_| Json::BigInt(value.into()), Json::Int))
        }

        fn visit_u64<E: serde::de::Error>(self, value: u64) -> Result<Json, E> {
            self.visit_i128(value.into())
        }

        fn visit_u128<E: serde::de::Error>(self, value: u128) -> Result<Json, E> {
            let value = i128::try_from(value).map_err(E::custom)?;
            self.visit_i128(value)
        }

        fn visit_f64<E>(self, value: f64) -> Result<Json, E> {
            Ok(Json::Float(value))
        }

        fn visit_str<E>(self, value: &str) -> Result<Json, E> {
            Ok(Json::String(value.into()))
        }

        fn visit_string<E>(self, value: String) -> Result<Json, E> {
            Ok(Json::String(value.into()))
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Json, A::Error> {
            let mut items = Vec::new();
            while let Some(item) = seq.next_element()? {
                items.push(item);
            }
            Ok(Json::List(items))
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Json, A::Error> {
            let mut entries = Vec::new();
            while let Some(entry) = map.next_entry::<BamlStr, Json>()? {
                entries.push(entry);
            }
            match &*entries {
                // `serde_json` also takes any object like this for a number.
                [(key, Json::String(number))]
                    if key == SERDE_JSON_NUMBER
                        && number
                            .starts_with(|first: char| first == '-' || first.is_ascii_digit()) =>
                {
                    parse_number(number)
                }
                _ => Ok(Json::Map(entries)),
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use serde::de::value::{Error, MapDeserializer};

        use super::{Deserialize, Json, SERDE_JSON_NUMBER};

        #[test]
        fn numbers_of_serde_json_with_arbitrary_precision() {
            let read = |text: &str| {
                let map = MapDeserializer::<_, Error>::new([(SERDE_JSON_NUMBER, text)].into_iter());
                Json::deserialize(map)
            };
            assert_eq!(read("7").unwrap(), Json::Int(7));
            assert_eq!(read("12.50").unwrap(), Json::Float(12.5));
            assert_eq!(read("1e3").unwrap(), Json::Float(1000.0));
            assert_eq!(
                read("9223372036854775808").unwrap(),
                Json::BigInt((1_i128 << 63).into())
            );
            assert!(read("170141183460469231731687303715884105729").is_err());
            assert!(matches!(read("hello").unwrap(), Json::Map(_)));
        }
    }
}
