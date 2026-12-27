//! Native BEP-092 implementation for `baml.json`.

#![allow(non_snake_case, non_camel_case_types, clippy::unused_async_trait_impl)]

// Links the definitions of the `baml_native_rt_*` hooks into the test binary.
#[cfg(all(test, not(target_family = "wasm")))]
extern crate bex2_runtime;

use std::{borrow::Cow, collections::HashMap, fmt};

use baml_native_rt::{Any, Gc, Root, Str};
use num_bigint::BigInt as NumBigInt;
use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};

pub mod bindings;
#[cfg(not(test))]
mod glue;

pub struct Natives;

/// Matches `baml_type::MAX_BIGINT_BITS`.
const MAX_BIGINT_BITS: u64 = 1 << 28;
/// Matches `baml_type::MAX_BIGINT_DECIMAL_DIGITS`.
#[allow(clippy::cast_possible_truncation)]
const MAX_BIGINT_DECIMAL_DIGITS: usize = (MAX_BIGINT_BITS / 3 + 2) as usize;

/// Internal token `serde_json` uses for numbers when `arbitrary_precision` is enabled.
const SERDE_JSON_NUMBER_TOKEN: &str = "$serde_json::private::Number";

enum JsonNumber {
    Int(i64),
    BigInt(NumBigInt),
    Float(f64),
}

enum NumberParseError {
    Parse(String),
    AllocFailure(String),
}

/// Validates RFC 8259 JSON number grammar (`-?(0|[1-9][0-9]*)(\.[0-9]+)?([eE][+-]?[0-9]+)?`).
fn is_valid_rfc8259_number(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    let mut i = 0;
    if i < bytes.len() && bytes[i] == b'-' {
        i += 1;
    }
    if i >= bytes.len() {
        return false;
    }
    if bytes[i] == b'0' {
        i += 1;
    } else if bytes[i].is_ascii_digit() {
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
    } else {
        return false;
    }
    if i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        let frac_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == frac_start {
            return false;
        }
    }
    if i < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E') {
        i += 1;
        if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
            i += 1;
        }
        let exp_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == exp_start {
            return false;
        }
    }
    i == bytes.len()
}

/// Scans valid JSON text for the first floating-point number token whose value
/// overflows `f64` and formats its 1-based `(line, column)` matching `bex_vm`.
struct OverflowCursor {
    locations: Vec<(usize, usize)>,
    next: usize,
}

impl OverflowCursor {
    fn advance_pos(line: &mut usize, col: &mut usize, s: &str) {
        for ch in s.chars() {
            if ch == '\n' {
                *line += 1;
                *col = 0;
            } else {
                *col += 1;
            }
        }
    }

    fn scan(text: &str) -> Self {
        let bytes = text.as_bytes();
        let mut locations = Vec::new();
        let mut i = 0;
        let mut pos_at = 0;
        let mut line = 1usize;
        let mut col = 0usize;
        while i < bytes.len() {
            match bytes[i] {
                b'"' => {
                    i += 1;
                    while i < bytes.len() {
                        if bytes[i] == b'\\' {
                            i = (i + 2).min(bytes.len());
                        } else if bytes[i] == b'"' {
                            i += 1;
                            break;
                        } else {
                            i += 1;
                        }
                    }
                }
                b'-' | b'0'..=b'9' => {
                    let start = i;
                    i += 1;
                    while i < bytes.len()
                        && matches!(bytes[i], b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-')
                    {
                        i += 1;
                    }
                    let token = &text[start..i];
                    if token.contains(['.', 'e', 'E'])
                        && !token.parse::<f64>().is_ok_and(f64::is_finite)
                    {
                        Self::advance_pos(&mut line, &mut col, &text[pos_at..i]);
                        pos_at = i;
                        locations.push((line, col));
                    }
                }
                _ => i += 1,
            }
        }
        Self { locations, next: 0 }
    }

    fn next_message(&mut self) -> String {
        if let Some(&(line, column)) = self.locations.get(self.next) {
            self.next += 1;
            format!("number out of range at line {line} column {column}")
        } else {
            "number out of range".to_owned()
        }
    }
}

fn classify_json_number(raw: &str) -> Result<JsonNumber, NumberParseError> {
    if !is_valid_rfc8259_number(raw) {
        return Err(NumberParseError::Parse(format!(
            "invalid JSON number: {raw}"
        )));
    }
    if !raw.contains('.') && !raw.contains('e') && !raw.contains('E') {
        if let Ok(i) = raw.parse::<i64>() {
            return Ok(JsonNumber::Int(i));
        }
        let digits = raw.strip_prefix('-').unwrap_or(raw);
        if digits.len() > MAX_BIGINT_DECIMAL_DIGITS {
            return Err(NumberParseError::AllocFailure(format!(
                "json.parse: integer has {} digits, exceeding bigint limit ({MAX_BIGINT_DECIMAL_DIGITS})",
                digits.len()
            )));
        }
        let bi = NumBigInt::parse_bytes(raw.as_bytes(), 10)
            .ok_or_else(|| NumberParseError::Parse(format!("invalid JSON number: {raw}")))?;
        return Ok(JsonNumber::BigInt(bi));
    }

    match raw.parse::<f64>() {
        Ok(f) if f.is_finite() => Ok(JsonNumber::Float(f)),
        _ => Err(NumberParseError::Parse("number out of range".to_owned())),
    }
}

/// Classifies a map key from `serde_json::Deserializer` without allocating for
/// unescaped keys.
///
/// Only `visit_borrowed_str` can come from `serde_json`'s internal
/// `NumberFieldDeserializer`; escaped or owned keys are always ordinary object
/// keys. Even when `MaybeNumberToken` is returned, the value visitor still
/// distinguishes a genuine `NumberDeserializer` (`visit_string`) from an
/// ordinary JSON object property (`visit_borrowed_str` / `visit_str` / etc.).
enum KeyClass<'de> {
    MaybeNumberToken,
    Key(Cow<'de, str>),
}

struct KeyClassSeed;

impl<'de> DeserializeSeed<'de> for KeyClassSeed {
    type Value = KeyClass<'de>;

    fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
    where
        D: de::Deserializer<'de>,
    {
        deserializer.deserialize_str(self)
    }
}

impl<'de> Visitor<'de> for KeyClassSeed {
    type Value = KeyClass<'de>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON object key")
    }

    fn visit_borrowed_str<E>(self, v: &'de str) -> Result<Self::Value, E> {
        if v == SERDE_JSON_NUMBER_TOKEN {
            Ok(KeyClass::MaybeNumberToken)
        } else {
            Ok(KeyClass::Key(Cow::Borrowed(v)))
        }
    }

    fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
        Ok(KeyClass::Key(Cow::Owned(v.to_owned())))
    }

    fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
        Ok(KeyClass::Key(Cow::Owned(v)))
    }
}

/// Zero-copy string seed for JSON object keys.
struct BorrowedStrSeed;

impl<'de> DeserializeSeed<'de> for BorrowedStrSeed {
    type Value = Cow<'de, str>;

    fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
    where
        D: de::Deserializer<'de>,
    {
        deserializer.deserialize_str(self)
    }
}

impl<'de> Visitor<'de> for BorrowedStrSeed {
    type Value = Cow<'de, str>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON string")
    }

    fn visit_borrowed_str<E>(self, v: &'de str) -> Result<Self::Value, E> {
        Ok(Cow::Borrowed(v))
    }

    fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
        Ok(Cow::Owned(v.to_owned()))
    }

    fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
        Ok(Cow::Owned(v))
    }
}

/// Distinguishes `serde_json::number::NumberDeserializer::next_value_seed`
/// (which exclusively invokes `visit_string` via `String::into_deserializer()`)
/// from an ordinary JSON object property value deserialized by
/// `serde_json::Deserializer::from_str` (which never invokes `visit_string`).
enum FirstTokenOrValue<V> {
    NumberToken(String),
    ObjectValue(V),
}

struct NumberTokenOrBamlSeed<'a, 's> {
    gc: &'a mut Gc<'s>,
    side_err: &'a mut Option<NumberParseError>,
}

impl<'de, 's> DeserializeSeed<'de> for NumberTokenOrBamlSeed<'_, 's> {
    type Value = FirstTokenOrValue<Root<'s, Any>>;

    fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
    where
        D: de::Deserializer<'de>,
    {
        deserializer.deserialize_any(self)
    }
}

impl<'de, 's> Visitor<'de> for NumberTokenOrBamlSeed<'_, 's> {
    type Value = FirstTokenOrValue<Root<'s, Any>>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON value or number token")
    }

    fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::NumberToken(v))
    }

    fn visit_borrowed_str<E>(self, v: &'de str) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::ObjectValue(
            self.gc.alloc_str(v).into_any(),
        ))
    }

    fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::ObjectValue(
            self.gc.alloc_str(v).into_any(),
        ))
    }

    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::ObjectValue(self.gc.alloc_null()))
    }

    fn visit_none<E>(self) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::ObjectValue(self.gc.alloc_null()))
    }

    fn visit_bool<E>(self, v: bool) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::ObjectValue(self.gc.alloc_bool(v)))
    }

    fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::ObjectValue(self.gc.alloc_int(v)))
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
        let val = BamlJsonSeed {
            gc: self.gc,
            side_err: self.side_err,
        }
        .visit_u64::<E>(v)?;
        Ok(FirstTokenOrValue::ObjectValue(val))
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Self::Value, E> {
        let val = BamlJsonSeed {
            gc: self.gc,
            side_err: self.side_err,
        }
        .visit_f64::<E>(v)?;
        Ok(FirstTokenOrValue::ObjectValue(val))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
        let val = BamlJsonSeed {
            gc: self.gc,
            side_err: self.side_err,
        }
        .visit_seq(seq)?;
        Ok(FirstTokenOrValue::ObjectValue(val))
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        let val = BamlJsonSeed {
            gc: self.gc,
            side_err: self.side_err,
        }
        .visit_map(map)?;
        Ok(FirstTokenOrValue::ObjectValue(val))
    }
}

/// Streams a `serde_json::Deserializer` directly into BAML GC objects without
/// allocating an intermediate `serde_json::Value` or `IndexMap`.
struct BamlJsonSeed<'a, 's> {
    gc: &'a mut Gc<'s>,
    side_err: &'a mut Option<NumberParseError>,
}

impl<'de, 's> DeserializeSeed<'de> for BamlJsonSeed<'_, 's> {
    type Value = Root<'s, Any>;

    fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
    where
        D: de::Deserializer<'de>,
    {
        deserializer.deserialize_any(self)
    }
}

impl<'de, 's> Visitor<'de> for BamlJsonSeed<'_, 's> {
    type Value = Root<'s, Any>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("any valid JSON value")
    }

    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(self.gc.alloc_null())
    }

    fn visit_none<E>(self) -> Result<Self::Value, E> {
        Ok(self.gc.alloc_null())
    }

    fn visit_bool<E>(self, v: bool) -> Result<Self::Value, E> {
        Ok(self.gc.alloc_bool(v))
    }

    fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
        Ok(self.gc.alloc_int(v))
    }

    fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
        if let Ok(i) = i64::try_from(v) {
            Ok(self.gc.alloc_int(i))
        } else {
            let bi = NumBigInt::from(v);
            Ok(self.gc.alloc_bigint(&bi.to_signed_bytes_le()).into_any())
        }
    }

    fn visit_f64<E>(self, v: f64) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        if v.is_finite() {
            Ok(self.gc.alloc_float(v))
        } else {
            *self.side_err = Some(NumberParseError::Parse("number out of range".to_owned()));
            Err(E::custom("non-finite float"))
        }
    }

    fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
        Ok(self.gc.alloc_str(v).into_any())
    }

    fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
        Ok(self.gc.alloc_str(&v).into_any())
    }

    fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
    where
        A: SeqAccess<'de>,
    {
        let mut builder = self.gc.json_array_builder(seq.size_hint().unwrap_or(0));
        loop {
            let mut has_elem = false;
            let step: Result<(), A::Error> = self.gc.try_scoped_unit(|sub| {
                let seed = BamlJsonSeed {
                    gc: sub,
                    side_err: self.side_err,
                };
                if let Some(elem) = seq.next_element_seed(seed)? {
                    has_elem = true;
                    builder.push(sub, elem);
                }
                Ok(())
            });
            step?;
            if !has_elem {
                break;
            }
        }
        Ok(builder.finish().into_any())
    }

    fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
    where
        A: MapAccess<'de>,
    {
        let Some(first_key) = map.next_key_seed(KeyClassSeed)? else {
            return Ok(self.gc.json_map_builder(0).finish().into_any());
        };
        let mut builder = match first_key {
            KeyClass::MaybeNumberToken => {
                match map.next_value_seed(NumberTokenOrBamlSeed {
                    gc: self.gc,
                    side_err: self.side_err,
                })? {
                    FirstTokenOrValue::NumberToken(raw) => {
                        return match classify_json_number(&raw) {
                            Ok(JsonNumber::Int(i)) => Ok(self.gc.alloc_int(i)),
                            Ok(JsonNumber::Float(f)) => Ok(self.gc.alloc_float(f)),
                            Ok(JsonNumber::BigInt(bi)) => {
                                Ok(self.gc.alloc_bigint(&bi.to_signed_bytes_le()).into_any())
                            }
                            Err(err) => {
                                *self.side_err = Some(err);
                                Err(de::Error::custom("number classification failed"))
                            }
                        };
                    }
                    FirstTokenOrValue::ObjectValue(v_root) => {
                        let mut b = self
                            .gc
                            .json_map_builder(map.size_hint().unwrap_or(0).max(4));
                        let k_root = self.gc.alloc_str(SERDE_JSON_NUMBER_TOKEN);
                        b.insert(self.gc, k_root, v_root);
                        b
                    }
                }
            }
            KeyClass::Key(first_key) => {
                let mut b = self
                    .gc
                    .json_map_builder(map.size_hint().unwrap_or(0).max(4));
                self.gc.try_scoped_unit(|sub| {
                    let k_root = sub.alloc_str(&first_key);
                    let v_root = map.next_value_seed(BamlJsonSeed {
                        gc: sub,
                        side_err: self.side_err,
                    })?;
                    b.insert(sub, k_root, v_root);
                    Ok(())
                })?;
                b
            }
        };

        loop {
            let mut has_entry = false;
            self.gc.try_scoped_unit(|sub| {
                let Some(next_k) = map.next_key_seed(BorrowedStrSeed)? else {
                    return Ok(());
                };
                has_entry = true;
                let k_root = sub.alloc_str(&next_k);
                let v_root = map.next_value_seed(BamlJsonSeed {
                    gc: sub,
                    side_err: self.side_err,
                })?;
                builder.insert(sub, k_root, v_root);
                Ok(())
            })?;
            if !has_entry {
                break;
            }
        }
        Ok(builder.finish().into_any())
    }
}

/// Cold fallback AST used only when streaming hits a number-conversion error,
/// so duplicate object keys (`{"x":1e400,"x":0}`) resolve last-value-wins
/// before reporting conversion errors on surviving values.
enum DeferredJson {
    Null,
    Bool(bool),
    Int(i64),
    BigInt(NumBigInt),
    Float(f64),
    String(String),
    Array(Vec<DeferredJson>),
    Object(Vec<(String, DeferredJson)>),
    NumberError(NumberParseError),
}

struct DeferredJsonSeed<'a> {
    overflows: &'a mut OverflowCursor,
}

impl<'de> DeserializeSeed<'de> for DeferredJsonSeed<'_> {
    type Value = DeferredJson;

    fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
    where
        D: de::Deserializer<'de>,
    {
        deserializer.deserialize_any(self)
    }
}

struct NumberTokenOrDeferredSeed<'a> {
    overflows: &'a mut OverflowCursor,
}

impl<'de> DeserializeSeed<'de> for NumberTokenOrDeferredSeed<'_> {
    type Value = FirstTokenOrValue<DeferredJson>;

    fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
    where
        D: de::Deserializer<'de>,
    {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for NumberTokenOrDeferredSeed<'_> {
    type Value = FirstTokenOrValue<DeferredJson>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON value or number token")
    }

    fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::NumberToken(v))
    }

    fn visit_borrowed_str<E>(self, v: &'de str) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::ObjectValue(DeferredJson::String(
            v.to_owned(),
        )))
    }

    fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::ObjectValue(DeferredJson::String(
            v.to_owned(),
        )))
    }

    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::ObjectValue(DeferredJson::Null))
    }

    fn visit_none<E>(self) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::ObjectValue(DeferredJson::Null))
    }

    fn visit_bool<E>(self, v: bool) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::ObjectValue(DeferredJson::Bool(v)))
    }

    fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::ObjectValue(DeferredJson::Int(v)))
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::ObjectValue(
            DeferredJsonSeed {
                overflows: self.overflows,
            }
            .visit_u64::<E>(v)?,
        ))
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::ObjectValue(
            DeferredJsonSeed {
                overflows: self.overflows,
            }
            .visit_f64::<E>(v)?,
        ))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
        Ok(FirstTokenOrValue::ObjectValue(
            DeferredJsonSeed {
                overflows: self.overflows,
            }
            .visit_seq(seq)?,
        ))
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        Ok(FirstTokenOrValue::ObjectValue(
            DeferredJsonSeed {
                overflows: self.overflows,
            }
            .visit_map(map)?,
        ))
    }
}

fn deferred_from_number_str(raw: &str, overflows: &mut OverflowCursor) -> DeferredJson {
    match classify_json_number(raw) {
        Ok(JsonNumber::Int(i)) => DeferredJson::Int(i),
        Ok(JsonNumber::BigInt(bi)) => DeferredJson::BigInt(bi),
        Ok(JsonNumber::Float(f)) => DeferredJson::Float(f),
        Err(NumberParseError::Parse(msg)) if msg == "number out of range" => {
            DeferredJson::NumberError(NumberParseError::Parse(overflows.next_message()))
        }
        Err(err) => DeferredJson::NumberError(err),
    }
}

impl<'de> Visitor<'de> for DeferredJsonSeed<'_> {
    type Value = DeferredJson;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("any valid JSON value")
    }

    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(DeferredJson::Null)
    }

    fn visit_none<E>(self) -> Result<Self::Value, E> {
        Ok(DeferredJson::Null)
    }

    fn visit_bool<E>(self, v: bool) -> Result<Self::Value, E> {
        Ok(DeferredJson::Bool(v))
    }

    fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
        Ok(DeferredJson::Int(v))
    }

    fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
        if let Ok(i) = i64::try_from(v) {
            Ok(DeferredJson::Int(i))
        } else {
            Ok(DeferredJson::BigInt(NumBigInt::from(v)))
        }
    }

    fn visit_f64<E>(self, v: f64) -> Result<Self::Value, E> {
        if v.is_finite() {
            Ok(DeferredJson::Float(v))
        } else {
            Ok(DeferredJson::NumberError(NumberParseError::Parse(
                self.overflows.next_message(),
            )))
        }
    }

    fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
        Ok(DeferredJson::String(v.to_owned()))
    }

    fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
        Ok(DeferredJson::String(v))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let mut items = Vec::with_capacity(seq.size_hint().unwrap_or(0));
        while let Some(elem) = seq.next_element_seed(DeferredJsonSeed {
            overflows: self.overflows,
        })? {
            items.push(elem);
        }
        Ok(DeferredJson::Array(items))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let Some(first_key) = map.next_key_seed(KeyClassSeed)? else {
            return Ok(DeferredJson::Object(Vec::new()));
        };
        let (first_key, first_val) = match first_key {
            KeyClass::MaybeNumberToken => match map.next_value_seed(NumberTokenOrDeferredSeed {
                overflows: self.overflows,
            })? {
                FirstTokenOrValue::NumberToken(raw) => {
                    return Ok(deferred_from_number_str(&raw, self.overflows));
                }
                FirstTokenOrValue::ObjectValue(val) => (SERDE_JSON_NUMBER_TOKEN.to_owned(), val),
            },
            KeyClass::Key(k) => (
                k.into_owned(),
                map.next_value_seed(DeferredJsonSeed {
                    overflows: self.overflows,
                })?,
            ),
        };

        let mut entries: Vec<(String, DeferredJson)> =
            Vec::with_capacity(map.size_hint().unwrap_or(0).max(4));
        entries.push((first_key, first_val));
        let mut index: Option<HashMap<String, usize>> = None;

        while let Some(k) = map.next_key_seed(BorrowedStrSeed)? {
            let v = map.next_value_seed(DeferredJsonSeed {
                overflows: self.overflows,
            })?;
            if let Some(ref mut idx_map) = index {
                if let Some(&pos) = idx_map.get(k.as_ref()) {
                    entries[pos].1 = v;
                } else {
                    let pos = entries.len();
                    let owned = k.into_owned();
                    idx_map.insert(owned.clone(), pos);
                    entries.push((owned, v));
                }
            } else if let Some((_, slot)) = entries.iter_mut().find(|(ek, _)| ek == k.as_ref()) {
                *slot = v;
            } else {
                entries.push((k.into_owned(), v));
                if entries.len() == 16 {
                    let mut idx_map = HashMap::with_capacity(32);
                    for (pos, (ek, _)) in entries.iter().enumerate() {
                        idx_map.insert(ek.clone(), pos);
                    }
                    index = Some(idx_map);
                }
            }
        }
        Ok(DeferredJson::Object(entries))
    }
}

fn materialize_deferred<'s>(
    gc: &mut Gc<'s>,
    node: DeferredJson,
) -> Result<Root<'s, Any>, NumberParseError> {
    match node {
        DeferredJson::Null => Ok(gc.alloc_null()),
        DeferredJson::Bool(b) => Ok(gc.alloc_bool(b)),
        DeferredJson::Int(i) => Ok(gc.alloc_int(i)),
        DeferredJson::BigInt(bi) => Ok(gc.alloc_bigint(&bi.to_signed_bytes_le()).into_any()),
        DeferredJson::Float(f) => Ok(gc.alloc_float(f)),
        DeferredJson::String(s) => Ok(gc.alloc_str(&s).into_any()),
        DeferredJson::NumberError(err) => Err(err),
        DeferredJson::Array(items) => {
            let mut builder = gc.json_array_builder(items.len());
            for item in items {
                gc.try_scoped_unit(|sub| {
                    let elem = materialize_deferred(sub, item)?;
                    builder.push(sub, elem);
                    Ok(())
                })?;
            }
            Ok(builder.finish().into_any())
        }
        DeferredJson::Object(entries) => {
            let mut builder = gc.json_map_builder(entries.len());
            for (k, v) in entries {
                gc.try_scoped_unit(|sub| {
                    let k_root = sub.alloc_str(&k);
                    let v_root = materialize_deferred(sub, v)?;
                    builder.insert(sub, k_root, v_root);
                    Ok(())
                })?;
            }
            Ok(builder.finish().into_any())
        }
    }
}

fn parse_deferred_into_gc<'s>(
    gc: &mut Gc<'s>,
    text: &str,
) -> Result<
    Root<'s, Any>,
    crate::bindings::GcThrow<'s, Root<'s, crate::bindings::json::ParseError::Instance>>,
> {
    let mut de = serde_json::Deserializer::from_str(text);
    let mut overflows = OverflowCursor::scan(text);
    let node = match (DeferredJsonSeed {
        overflows: &mut overflows,
    })
    .deserialize(&mut de)
    {
        Ok(n) => n,
        Err(e) => {
            return Err(gc
                .alloc_owned(crate::bindings::json::ParseError::Owned {
                    message: e.to_string(),
                })
                .into());
        }
    };
    if let Err(e) = de.end() {
        return Err(gc
            .alloc_owned(crate::bindings::json::ParseError::Owned {
                message: e.to_string(),
            })
            .into());
    }
    match materialize_deferred(gc, node) {
        Ok(root) => Ok(root),
        Err(NumberParseError::Parse(message)) => Err(gc
            .alloc_owned(crate::bindings::json::ParseError::Owned { message })
            .into()),
        Err(NumberParseError::AllocFailure(message)) => Err(crate::bindings::GcThrow::Panic(
            crate::bindings::Panic::AllocFailure(
                gc.alloc_owned(crate::bindings::panics::AllocFailure::Owned { message }),
            ),
        )),
    }
}

impl crate::bindings::json::Rust for Natives {
    fn parse<'s>(
        gc: &mut Gc<'s>,
        s: Root<'s, Str>,
    ) -> Result<
        Root<'s, Any>,
        crate::bindings::GcThrow<'s, Root<'s, crate::bindings::json::ParseError::Instance>>,
    > {
        let text = gc.str(&s).to_owned();
        let mut de = serde_json::Deserializer::from_str(&text);
        let mut side_err: Option<NumberParseError> = None;
        let root_res = BamlJsonSeed {
            gc,
            side_err: &mut side_err,
        }
        .deserialize(&mut de);
        match root_res {
            Ok(root) => match de.end() {
                Ok(()) => Ok(root),
                Err(e) => Err(gc
                    .alloc_owned(crate::bindings::json::ParseError::Owned {
                        message: e.to_string(),
                    })
                    .into()),
            },
            Err(e) => {
                if side_err.is_some() {
                    // Retry once with deferred number validation so duplicate keys
                    // (e.g. `{"x":1e400,"x":0}`) resolve last-value-wins before
                    // reporting conversion errors on surviving values.
                    return parse_deferred_into_gc(gc, &text);
                }
                Err(gc
                    .alloc_owned(crate::bindings::json::ParseError::Owned {
                        message: e.to_string(),
                    })
                    .into())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use num_bigint::BigInt as NumBigInt;

    use crate::{JsonNumber, NumberParseError, classify_json_number};

    #[test]
    fn json_number_classification() {
        assert!(matches!(
            classify_json_number("42"),
            Ok(JsonNumber::Int(42))
        ));
        assert!(matches!(classify_json_number("-0"), Ok(JsonNumber::Int(0))));
        assert!(matches!(
            classify_json_number("999999999999999999999999999999"),
            Ok(JsonNumber::BigInt(ref bi)) if *bi == "999999999999999999999999999999".parse::<NumBigInt>().unwrap()
        ));
        assert!(matches!(
            classify_json_number("1.5"),
            Ok(JsonNumber::Float(f)) if (f - 1.5).abs() < f64::EPSILON
        ));
        assert!(matches!(
            classify_json_number("1e400"),
            Err(NumberParseError::Parse(_))
        ));
    }
}
