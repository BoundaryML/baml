//! Direct streaming JSON deserialization (`serde_json::Deserializer` → BAML GC
//! objects) and zero-intermediate-tree `baml.json.to<T>` decoding.
//!
//! Keeps `serde_json`'s battle-tested RFC 8259 scanner while eliminating the
//! intermediate `serde_json::Value` (`IndexMap`) and `JsonNode` trees on the
//! fast path for both native and WebAssembly builds.

use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    fmt, ptr,
};

use baml_type::{RealizedTy, TyTemplate};
use bex2_abi::{
    OSWorker, array_storage_data_ptr, instance_slots_ptr, value_as_raw_ptr, value_layout,
};
use bex2_heap_types::{
    ArrayObject, ClassField, ClassKind, ClassObject, EnumObject, EnumVariantObject, ObjectLayout,
    ThinPtr, TypeAliasObject, TypeHead, TypeObject, Value,
};
use num_bigint::BigInt;
use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};

use crate::{
    json::{
        CYCLIC_JSON_MSG, DecodeErr, JsonNode, JsonReadOpts, JsonTy, alloc_typed_map,
        dynamic_json_elem_type, empty_value_for_ty, field_json_key, json_alias_head,
        parse_decimal_bigint, parse_enum_variant_str, parse_json_map_key, realize_json_ty,
        realize_json_ty_to_type_ptr, store_class_type_args, ty_accepts_null,
    },
    native_stack::{on_thread_stack, stack_has_less_than, stack_is_low},
    ops::{
        MAX_RECURSION_DEPTH, alloc_num_bigint, array_push, bigint_to_num, map_set, map_set_fast,
        read_str, resolve_custom_enum_from_json_hook, resolve_custom_from_json_hook,
        snapshot_array_len_and_storage, snapshot_map_entries_rooted, substitute_template_ty,
        unwrap_cells,
    },
};

/// Internal map key token emitted by `serde_json` when `arbitrary_precision` is enabled.
const SERDE_JSON_NUMBER_TOKEN: &str = "$serde_json::private::Number";

// ============================================================================
// Shared zero-copy key / number seeds for `serde_json::Deserializer`
// ============================================================================

/// Classifies a map key from `serde_json::Deserializer` without allocating for
/// unescaped keys.
///
/// Only `visit_borrowed_str` can originate from `serde_json`'s internal
/// `NumberFieldDeserializer`; escaped (`visit_str`) or owned (`visit_string`)
/// keys are always ordinary JSON object keys. Even for `MaybeNumberToken`, the
/// value seed still distinguishes a genuine `NumberDeserializer` (`visit_string`
/// via `String::into_deserializer()`) from an ordinary JSON object property
/// (`serde_json::Deserializer::from_str` never calls `visit_string`).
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

/// Result of reading the first value when the first key matched
/// [`SERDE_JSON_NUMBER_TOKEN`]: distinguishes a genuine `serde_json`
/// `NumberDeserializer` (`visit_string`) from an ordinary JSON object entry.
enum FirstTokenOrValue<V> {
    NumberToken(String),
    ObjectValue(V),
}

/// Strictly accepts ONLY a genuine `serde_json::number::NumberDeserializer`
/// value (`visit_string`), rejecting ordinary JSON object properties like
/// `{"$serde_json::private::Number":"01"}`.
struct StrictNumberTokenSeed;

impl<'de> DeserializeSeed<'de> for StrictNumberTokenSeed {
    type Value = Option<String>;

    fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
    where
        D: de::Deserializer<'de>,
    {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for StrictNumberTokenSeed {
    type Value = Option<String>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON number token")
    }

    fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
        Ok(Some(v))
    }

    fn visit_borrowed_str<E>(self, _: &'de str) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_none<E>(self) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        while seq.next_element::<de::IgnoredAny>()?.is_some() {}
        Ok(None)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        while map
            .next_entry::<de::IgnoredAny, de::IgnoredAny>()?
            .is_some()
        {}
        Ok(None)
    }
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

enum ParsedNumber {
    Int(i64),
    BigInt(BigInt),
    Float(f64),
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

fn classify_number_str(raw: &str) -> Result<ParsedNumber, String> {
    if !is_valid_rfc8259_number(raw) {
        return Err(format!("invalid JSON number `{raw}`"));
    }
    if !raw.contains('.') && !raw.contains('e') && !raw.contains('E') {
        if let Ok(i) = raw.parse::<i64>() {
            return Ok(ParsedNumber::Int(i));
        }
        if let Some(bi) = parse_decimal_bigint(raw) {
            return Ok(ParsedNumber::BigInt(bi));
        }
        return Err(format!("JSON integer `{raw}` exceeds bigint limit"));
    }
    match raw.parse::<f64>() {
        Ok(f) if f.is_finite() => Ok(ParsedNumber::Float(f)),
        _ => Err("number out of range".to_owned()),
    }
}

// ============================================================================
// 1. Streaming `serde_json::Deserializer` → `JsonNode` (skips `serde_json::Value`)
// ============================================================================

struct NumberTokenOrJsonNodeSeed<'a> {
    num_err: &'a mut Option<String>,
}

impl<'de> DeserializeSeed<'de> for NumberTokenOrJsonNodeSeed<'_> {
    type Value = FirstTokenOrValue<JsonNode>;

    fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
    where
        D: de::Deserializer<'de>,
    {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for NumberTokenOrJsonNodeSeed<'_> {
    type Value = FirstTokenOrValue<JsonNode>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON value or number token")
    }

    fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::NumberToken(v))
    }

    fn visit_borrowed_str<E>(self, v: &'de str) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::ObjectValue(JsonNode::String(
            v.to_owned(),
        )))
    }

    fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::ObjectValue(JsonNode::String(
            v.to_owned(),
        )))
    }

    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::ObjectValue(JsonNode::Null))
    }

    fn visit_none<E>(self) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::ObjectValue(JsonNode::Null))
    }

    fn visit_bool<E>(self, v: bool) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::ObjectValue(JsonNode::Bool(v)))
    }

    fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::ObjectValue(JsonNode::Int(v)))
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::ObjectValue(
            JsonNodeSeed {
                num_err: self.num_err,
            }
            .visit_u64::<E>(v)?,
        ))
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::ObjectValue(
            JsonNodeSeed {
                num_err: self.num_err,
            }
            .visit_f64::<E>(v)?,
        ))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
        Ok(FirstTokenOrValue::ObjectValue(
            JsonNodeSeed {
                num_err: self.num_err,
            }
            .visit_seq(seq)?,
        ))
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        Ok(FirstTokenOrValue::ObjectValue(
            JsonNodeSeed {
                num_err: self.num_err,
            }
            .visit_map(map)?,
        ))
    }
}

/// Cold fallback AST used only when `JsonNodeSeed` hits a number-conversion
/// error, so duplicate object keys (`{"x":1e400,"x":0}`) resolve last-value-wins
/// before reporting conversion errors on surviving values.
enum DeferredNode {
    Valid(JsonNode),
    NumberErr(String),
    Array(Vec<DeferredNode>),
    Object(Vec<(String, DeferredNode)>),
}

struct DeferredNodeSeed<'a> {
    overflows: &'a mut OverflowCursor,
}

impl<'de> DeserializeSeed<'de> for DeferredNodeSeed<'_> {
    type Value = DeferredNode;

    fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
    where
        D: de::Deserializer<'de>,
    {
        deserializer.deserialize_any(self)
    }
}

struct NumberTokenOrDeferredNodeSeed<'a> {
    overflows: &'a mut OverflowCursor,
}

impl<'de> DeserializeSeed<'de> for NumberTokenOrDeferredNodeSeed<'_> {
    type Value = FirstTokenOrValue<DeferredNode>;

    fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
    where
        D: de::Deserializer<'de>,
    {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for NumberTokenOrDeferredNodeSeed<'_> {
    type Value = FirstTokenOrValue<DeferredNode>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON value or number token")
    }

    fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::NumberToken(v))
    }

    fn visit_borrowed_str<E>(self, v: &'de str) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::ObjectValue(DeferredNode::Valid(
            JsonNode::String(v.to_owned()),
        )))
    }

    fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::ObjectValue(DeferredNode::Valid(
            JsonNode::String(v.to_owned()),
        )))
    }

    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::ObjectValue(DeferredNode::Valid(
            JsonNode::Null,
        )))
    }

    fn visit_none<E>(self) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::ObjectValue(DeferredNode::Valid(
            JsonNode::Null,
        )))
    }

    fn visit_bool<E>(self, v: bool) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::ObjectValue(DeferredNode::Valid(
            JsonNode::Bool(v),
        )))
    }

    fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::ObjectValue(DeferredNode::Valid(
            JsonNode::Int(v),
        )))
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::ObjectValue(
            DeferredNodeSeed {
                overflows: self.overflows,
            }
            .visit_u64::<E>(v)?,
        ))
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::ObjectValue(
            DeferredNodeSeed {
                overflows: self.overflows,
            }
            .visit_f64::<E>(v)?,
        ))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
        Ok(FirstTokenOrValue::ObjectValue(
            DeferredNodeSeed {
                overflows: self.overflows,
            }
            .visit_seq(seq)?,
        ))
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        Ok(FirstTokenOrValue::ObjectValue(
            DeferredNodeSeed {
                overflows: self.overflows,
            }
            .visit_map(map)?,
        ))
    }
}

impl<'de> Visitor<'de> for DeferredNodeSeed<'_> {
    type Value = DeferredNode;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("any valid JSON value")
    }

    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(DeferredNode::Valid(JsonNode::Null))
    }

    fn visit_none<E>(self) -> Result<Self::Value, E> {
        Ok(DeferredNode::Valid(JsonNode::Null))
    }

    fn visit_bool<E>(self, v: bool) -> Result<Self::Value, E> {
        Ok(DeferredNode::Valid(JsonNode::Bool(v)))
    }

    fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
        Ok(DeferredNode::Valid(JsonNode::Int(v)))
    }

    fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
        if let Ok(i) = i64::try_from(v) {
            Ok(DeferredNode::Valid(JsonNode::Int(i)))
        } else {
            Ok(DeferredNode::Valid(JsonNode::BigInt(BigInt::from(v))))
        }
    }

    fn visit_f64<E>(self, v: f64) -> Result<Self::Value, E> {
        if v.is_finite() {
            Ok(DeferredNode::Valid(JsonNode::Float(v)))
        } else {
            Ok(DeferredNode::NumberErr(self.overflows.next_message()))
        }
    }

    fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
        Ok(DeferredNode::Valid(JsonNode::String(v.to_owned())))
    }

    fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
        Ok(DeferredNode::Valid(JsonNode::String(v)))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let mut items = Vec::with_capacity(seq.size_hint().unwrap_or(0));
        while let Some(elem) = seq.next_element_seed(DeferredNodeSeed {
            overflows: self.overflows,
        })? {
            items.push(elem);
        }
        Ok(DeferredNode::Array(items))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let Some(first_key) = map.next_key_seed(KeyClassSeed)? else {
            return Ok(DeferredNode::Object(Vec::new()));
        };
        let (first_key, first_val) = match first_key {
            KeyClass::MaybeNumberToken => {
                match map.next_value_seed(NumberTokenOrDeferredNodeSeed {
                    overflows: self.overflows,
                })? {
                    FirstTokenOrValue::NumberToken(raw) => {
                        return Ok(match classify_number_str(&raw) {
                            Ok(ParsedNumber::Int(i)) => DeferredNode::Valid(JsonNode::Int(i)),
                            Ok(ParsedNumber::BigInt(bi)) => {
                                DeferredNode::Valid(JsonNode::BigInt(bi))
                            }
                            Ok(ParsedNumber::Float(f)) => DeferredNode::Valid(JsonNode::Float(f)),
                            Err(msg) if msg == "number out of range" => {
                                DeferredNode::NumberErr(self.overflows.next_message())
                            }
                            Err(msg) => DeferredNode::NumberErr(msg),
                        });
                    }
                    FirstTokenOrValue::ObjectValue(val) => {
                        (SERDE_JSON_NUMBER_TOKEN.to_owned(), val)
                    }
                }
            }
            KeyClass::Key(k) => (
                k.into_owned(),
                map.next_value_seed(DeferredNodeSeed {
                    overflows: self.overflows,
                })?,
            ),
        };

        let mut entries: Vec<(String, DeferredNode)> =
            Vec::with_capacity(map.size_hint().unwrap_or(0).max(4));
        entries.push((first_key, first_val));
        let mut index: Option<HashMap<String, usize>> = None;
        while let Some(k) = map.next_key_seed(BorrowedStrSeed)? {
            let v = map.next_value_seed(DeferredNodeSeed {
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
        Ok(DeferredNode::Object(entries))
    }
}

fn resolve_deferred_node(node: DeferredNode) -> Result<JsonNode, String> {
    match node {
        DeferredNode::Valid(n) => Ok(n),
        DeferredNode::NumberErr(msg) => Err(msg),
        DeferredNode::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(resolve_deferred_node(item)?);
            }
            Ok(JsonNode::Array(out))
        }
        DeferredNode::Object(entries) => {
            let mut out = Vec::with_capacity(entries.len());
            for (k, v) in entries {
                out.push((k, resolve_deferred_node(v)?));
            }
            Ok(JsonNode::Object(out))
        }
    }
}

struct JsonNodeSeed<'a> {
    num_err: &'a mut Option<String>,
}

impl<'de> DeserializeSeed<'de> for JsonNodeSeed<'_> {
    type Value = JsonNode;

    fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
    where
        D: de::Deserializer<'de>,
    {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for JsonNodeSeed<'_> {
    type Value = JsonNode;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("any valid JSON value")
    }

    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(JsonNode::Null)
    }

    fn visit_none<E>(self) -> Result<Self::Value, E> {
        Ok(JsonNode::Null)
    }

    fn visit_bool<E>(self, v: bool) -> Result<Self::Value, E> {
        Ok(JsonNode::Bool(v))
    }

    fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
        Ok(JsonNode::Int(v))
    }

    fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
        if let Ok(i) = i64::try_from(v) {
            Ok(JsonNode::Int(i))
        } else {
            Ok(JsonNode::BigInt(BigInt::from(v)))
        }
    }

    fn visit_f64<E>(self, v: f64) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        if v.is_finite() {
            Ok(JsonNode::Float(v))
        } else {
            *self.num_err = Some("number out of range".to_owned());
            Err(E::custom("non-finite float"))
        }
    }

    fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
        Ok(JsonNode::String(v.to_owned()))
    }

    fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
        Ok(JsonNode::String(v))
    }

    fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
    where
        A: SeqAccess<'de>,
    {
        let mut items = Vec::with_capacity(seq.size_hint().unwrap_or(0));
        while let Some(elem) = seq.next_element_seed(JsonNodeSeed {
            num_err: self.num_err,
        })? {
            items.push(elem);
        }
        Ok(JsonNode::Array(items))
    }

    fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
    where
        A: MapAccess<'de>,
    {
        let Some(first_key) = map.next_key_seed(KeyClassSeed)? else {
            return Ok(JsonNode::Object(Vec::new()));
        };
        let (first_key, first_val) = match first_key {
            KeyClass::MaybeNumberToken => match map.next_value_seed(NumberTokenOrJsonNodeSeed {
                num_err: self.num_err,
            })? {
                FirstTokenOrValue::NumberToken(raw) => {
                    return match classify_number_str(&raw) {
                        Ok(ParsedNumber::Int(i)) => Ok(JsonNode::Int(i)),
                        Ok(ParsedNumber::BigInt(bi)) => Ok(JsonNode::BigInt(bi)),
                        Ok(ParsedNumber::Float(f)) => Ok(JsonNode::Float(f)),
                        Err(msg) => {
                            *self.num_err = Some(msg);
                            Err(de::Error::custom("number overflow"))
                        }
                    };
                }
                FirstTokenOrValue::ObjectValue(val) => (SERDE_JSON_NUMBER_TOKEN.to_owned(), val),
            },
            KeyClass::Key(k) => (
                k.into_owned(),
                map.next_value_seed(JsonNodeSeed {
                    num_err: self.num_err,
                })?,
            ),
        };

        let mut entries: Vec<(String, JsonNode)> =
            Vec::with_capacity(map.size_hint().unwrap_or(0).max(4));
        entries.push((first_key, first_val));

        // Preserve first-key insertion order on duplicate keys (matches `serde_json` `preserve_order`).
        // Switch to a hash index once an object grows past 16 entries so large objects stay O(n).
        let mut index: Option<HashMap<String, usize>> = None;
        while let Some(k) = map.next_key_seed(BorrowedStrSeed)? {
            let v = map.next_value_seed(JsonNodeSeed {
                num_err: self.num_err,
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
        Ok(JsonNode::Object(entries))
    }
}

/// More stack than parsing a [`JsonNode`] with 128 levels takes.
const JSON_NODE_STACK: usize = 256 * 1024;

/// Parses a JSON string directly into a [`JsonNode`] via `serde_json::Deserializer`,
/// skipping the intermediate `serde_json::Value` (`IndexMap`) allocation.
pub(crate) fn parse_json_str_to_node(w: &OSWorker, raw: &str) -> Result<JsonNode, String> {
    // The seeds below have no worker to ask at each of their 128 levels.
    if stack_has_less_than(w, JSON_NODE_STACK) {
        return on_thread_stack(w, || parse_json_str_to_node(w, raw));
    }
    let mut de = serde_json::Deserializer::from_str(raw);
    let mut num_err = None;
    let res = JsonNodeSeed {
        num_err: &mut num_err,
    }
    .deserialize(&mut de);
    match res {
        Ok(node) => {
            de.end().map_err(|e| e.to_string())?;
            Ok(node)
        }
        Err(e) => {
            if num_err.is_some() {
                // Retry once with deferred number validation so duplicate keys
                // (e.g. `{"x":1e400,"x":0}`) resolve last-value-wins before
                // reporting conversion errors on surviving values.
                let mut de2 = serde_json::Deserializer::from_str(raw);
                let mut overflows = OverflowCursor::scan(raw);
                let deferred = (DeferredNodeSeed {
                    overflows: &mut overflows,
                })
                .deserialize(&mut de2)
                .map_err(|e2| e2.to_string())?;
                de2.end().map_err(|e2| e2.to_string())?;
                return resolve_deferred_node(deferred);
            }
            Err(e.to_string())
        }
    }
}

// ============================================================================
// 2. Direct streaming `serde_json::Deserializer` → typed BAML GC objects
// ============================================================================

/// Outcome of attempting direct streaming decode from raw JSON text.
pub(crate) enum DirectParseErr {
    /// Syntax error or float overflow before any schema bailout.
    Parse(String),
    /// Hit a type or mismatch better handled by the full `JsonNode` / resumable path.
    ///
    /// Type mismatches also fall back so the full parser validates trailing JSON
    /// syntax first (`ParseError` takes precedence over `DecodeError`).
    Fallback,
}

enum StreamSideErr {
    Fallback,
}

struct NumberTokenOrDynamicJsonSeed<'a> {
    w: &'a mut OSWorker,
    json_ty: ThinPtr<TypeObject>,
    depth: usize,
    side_err: &'a mut Option<StreamSideErr>,
}

impl<'de> DeserializeSeed<'de> for NumberTokenOrDynamicJsonSeed<'_> {
    type Value = FirstTokenOrValue<Value>;

    fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
    where
        D: de::Deserializer<'de>,
    {
        if stack_is_low(self.w) {
            let worker = ptr::from_ref::<OSWorker>(self.w);
            return on_thread_stack(unsafe { &*worker }, || self.deserialize(deserializer));
        }
        if self.depth >= MAX_RECURSION_DEPTH {
            *self.side_err = Some(StreamSideErr::Fallback);
            return Err(de::Error::custom("depth"));
        }
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for NumberTokenOrDynamicJsonSeed<'_> {
    type Value = FirstTokenOrValue<Value>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON value or number token")
    }

    fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::NumberToken(v))
    }

    fn visit_borrowed_str<E>(self, v: &'de str) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::ObjectValue(self.w.alloc_string_val(v)))
    }

    fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::ObjectValue(self.w.alloc_string_val(v)))
    }

    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::ObjectValue(Value::NULL))
    }

    fn visit_none<E>(self) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::ObjectValue(Value::NULL))
    }

    fn visit_bool<E>(self, v: bool) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::ObjectValue(Value::boolean(v)))
    }

    fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::ObjectValue(Value::int(v)))
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::ObjectValue(
            StreamDynamicJsonSeed {
                w: self.w,
                json_ty: self.json_ty,
                depth: self.depth,
                side_err: self.side_err,
            }
            .visit_u64::<E>(v)?,
        ))
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::ObjectValue(
            StreamDynamicJsonSeed {
                w: self.w,
                json_ty: self.json_ty,
                depth: self.depth,
                side_err: self.side_err,
            }
            .visit_f64::<E>(v)?,
        ))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
        Ok(FirstTokenOrValue::ObjectValue(
            StreamDynamicJsonSeed {
                w: self.w,
                json_ty: self.json_ty,
                depth: self.depth,
                side_err: self.side_err,
            }
            .visit_seq(seq)?,
        ))
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        Ok(FirstTokenOrValue::ObjectValue(
            StreamDynamicJsonSeed {
                w: self.w,
                json_ty: self.json_ty,
                depth: self.depth,
                side_err: self.side_err,
            }
            .visit_map(map)?,
        ))
    }
}

/// Zero-allocation JSON value validator used for unknown fields in `ClassVisitor`.
///
/// Unlike `serde::de::IgnoredAny`, this validates string escapes/lone surrogates
/// and number conversion bounds without allocating any BAML GC objects. Number
/// overflows fall back so duplicate-key resolution runs before throwing `ParseError`.
struct ValidateJsonValueSeed<'a> {
    side_err: &'a mut Option<StreamSideErr>,
}

impl<'de> DeserializeSeed<'de> for ValidateJsonValueSeed<'_> {
    type Value = ();

    fn deserialize<D>(self, deserializer: D) -> Result<(), D::Error>
    where
        D: de::Deserializer<'de>,
    {
        deserializer.deserialize_any(self)
    }
}

struct NumberTokenOrValidateSeed<'a> {
    side_err: &'a mut Option<StreamSideErr>,
}

impl<'de> DeserializeSeed<'de> for NumberTokenOrValidateSeed<'_> {
    type Value = FirstTokenOrValue<()>;

    fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
    where
        D: de::Deserializer<'de>,
    {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for NumberTokenOrValidateSeed<'_> {
    type Value = FirstTokenOrValue<()>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("any valid JSON value")
    }

    fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::NumberToken(v))
    }

    fn visit_borrowed_str<E>(self, _: &'de str) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::ObjectValue(()))
    }

    fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::ObjectValue(()))
    }

    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::ObjectValue(()))
    }

    fn visit_none<E>(self) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::ObjectValue(()))
    }

    fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::ObjectValue(()))
    }

    fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::ObjectValue(()))
    }

    fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
        Ok(FirstTokenOrValue::ObjectValue(()))
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Self::Value, E> {
        ValidateJsonValueSeed {
            side_err: self.side_err,
        }
        .visit_f64::<E>(v)?;
        Ok(FirstTokenOrValue::ObjectValue(()))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
        ValidateJsonValueSeed {
            side_err: self.side_err,
        }
        .visit_seq(seq)?;
        Ok(FirstTokenOrValue::ObjectValue(()))
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        ValidateJsonValueSeed {
            side_err: self.side_err,
        }
        .visit_map(map)?;
        Ok(FirstTokenOrValue::ObjectValue(()))
    }
}

impl<'de> Visitor<'de> for ValidateJsonValueSeed<'_> {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("any valid JSON value")
    }

    fn visit_unit<E>(self) -> Result<(), E> {
        Ok(())
    }

    fn visit_none<E>(self) -> Result<(), E> {
        Ok(())
    }

    fn visit_bool<E>(self, _: bool) -> Result<(), E> {
        Ok(())
    }

    fn visit_i64<E>(self, _: i64) -> Result<(), E> {
        Ok(())
    }

    fn visit_u64<E>(self, _: u64) -> Result<(), E> {
        Ok(())
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> Result<(), E> {
        if v.is_finite() {
            Ok(())
        } else {
            *self.side_err = Some(StreamSideErr::Fallback);
            Err(E::custom("non-finite float"))
        }
    }

    fn visit_borrowed_str<E>(self, _: &'de str) -> Result<(), E> {
        Ok(())
    }

    fn visit_str<E>(self, _: &str) -> Result<(), E> {
        Ok(())
    }

    fn visit_string<E>(self, _: String) -> Result<(), E> {
        Ok(())
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        while seq
            .next_element_seed(ValidateJsonValueSeed {
                side_err: self.side_err,
            })?
            .is_some()
        {}
        Ok(())
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        let Some(first_key) = map.next_key_seed(KeyClassSeed)? else {
            return Ok(());
        };
        match first_key {
            KeyClass::MaybeNumberToken => match map.next_value_seed(NumberTokenOrValidateSeed {
                side_err: self.side_err,
            })? {
                FirstTokenOrValue::NumberToken(raw) => {
                    return match classify_number_str(&raw) {
                        Ok(_) => Ok(()),
                        Err(_) => {
                            *self.side_err = Some(StreamSideErr::Fallback);
                            Err(de::Error::custom("number overflow"))
                        }
                    };
                }
                FirstTokenOrValue::ObjectValue(()) => {}
            },
            KeyClass::Key(_) => {
                map.next_value_seed(ValidateJsonValueSeed {
                    side_err: self.side_err,
                })?;
            }
        }
        while map.next_key_seed(BorrowedStrSeed)?.is_some() {
            map.next_value_seed(ValidateJsonValueSeed {
                side_err: self.side_err,
            })?;
        }
        Ok(())
    }
}

/// Streams a `serde_json::Deserializer` directly into dynamic BAML `json` GC values.
struct StreamDynamicJsonSeed<'a> {
    w: &'a mut OSWorker,
    json_ty: ThinPtr<TypeObject>,
    depth: usize,
    side_err: &'a mut Option<StreamSideErr>,
}

impl<'de> DeserializeSeed<'de> for StreamDynamicJsonSeed<'_> {
    type Value = Value;

    fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
    where
        D: de::Deserializer<'de>,
    {
        if stack_is_low(self.w) {
            let worker = ptr::from_ref::<OSWorker>(self.w);
            return on_thread_stack(unsafe { &*worker }, || self.deserialize(deserializer));
        }
        if self.depth >= MAX_RECURSION_DEPTH {
            *self.side_err = Some(StreamSideErr::Fallback);
            return Err(de::Error::custom("depth"));
        }
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for StreamDynamicJsonSeed<'_> {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("any valid JSON value")
    }

    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(Value::NULL)
    }

    fn visit_none<E>(self) -> Result<Self::Value, E> {
        Ok(Value::NULL)
    }

    fn visit_bool<E>(self, v: bool) -> Result<Self::Value, E> {
        Ok(Value::boolean(v))
    }

    fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
        Ok(Value::int(v))
    }

    fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
        if let Ok(i) = i64::try_from(v) {
            Ok(Value::int(i))
        } else {
            Ok(alloc_num_bigint(self.w, &BigInt::from(v)))
        }
    }

    fn visit_f64<E>(self, v: f64) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        if v.is_finite() {
            Ok(Value::float(v))
        } else {
            *self.side_err = Some(StreamSideErr::Fallback);
            Err(E::custom("non-finite float"))
        }
    }

    fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
        Ok(self.w.alloc_string_val(v))
    }

    fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
        Ok(self.w.alloc_string_val(&v))
    }

    fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
    where
        A: SeqAccess<'de>,
    {
        let mark = self.w.root_mark();
        let arr = self
            .w
            .alloc_array_val(seq.size_hint().unwrap_or(0), self.json_ty);
        let r_arr = self.w.push_root(arr);
        loop {
            match seq.next_element_seed(StreamDynamicJsonSeed {
                w: self.w,
                json_ty: self.json_ty,
                depth: self.depth + 1,
                side_err: self.side_err,
            }) {
                Ok(Some(elem)) => {
                    let cur_arr = self.w.get_root(r_arr);
                    unsafe { array_push(self.w, cur_arr, elem) };
                }
                Ok(None) => break,
                Err(e) => {
                    self.w.pop_roots_to(mark);
                    return Err(e);
                }
            }
        }
        let out = self.w.get_root(r_arr);
        self.w.pop_roots_to(mark);
        Ok(out)
    }

    fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
    where
        A: MapAccess<'de>,
    {
        let Some(first_key) = map.next_key_seed(KeyClassSeed)? else {
            let str_ty = self.w.sentinels().string_type;
            return Ok(self.w.alloc_map_val(0, str_ty, self.json_ty));
        };
        let mark = self.w.root_mark();
        let str_ty = self.w.sentinels().string_type;
        let r_map = match first_key {
            KeyClass::MaybeNumberToken => {
                match map.next_value_seed(NumberTokenOrDynamicJsonSeed {
                    w: self.w,
                    json_ty: self.json_ty,
                    depth: self.depth + 1,
                    side_err: self.side_err,
                })? {
                    FirstTokenOrValue::NumberToken(raw) => {
                        return match classify_number_str(&raw) {
                            Ok(ParsedNumber::Int(i)) => Ok(Value::int(i)),
                            Ok(ParsedNumber::BigInt(bi)) => Ok(alloc_num_bigint(self.w, &bi)),
                            Ok(ParsedNumber::Float(f)) => Ok(Value::float(f)),
                            Err(_) => {
                                *self.side_err = Some(StreamSideErr::Fallback);
                                Err(de::Error::custom("number overflow"))
                            }
                        };
                    }
                    FirstTokenOrValue::ObjectValue(first_val) => {
                        let r_val = self.w.push_root(first_val);
                        let m = self.w.alloc_map_val(
                            map.size_hint().unwrap_or(0).max(4),
                            str_ty,
                            self.json_ty,
                        );
                        let r_map = self.w.push_root(m);
                        let k_val = self.w.alloc_string_val(SERDE_JSON_NUMBER_TOKEN);
                        let cur_map = self.w.get_root(r_map);
                        let cur_val = self.w.get_root(r_val);
                        unsafe { map_set(self.w, cur_map, k_val, cur_val) };
                        let saved_map = self.w.get_root(r_map);
                        self.w.pop_roots_to(mark);
                        self.w.push_root(saved_map)
                    }
                }
            }
            KeyClass::Key(first_key) => {
                let m =
                    self.w
                        .alloc_map_val(map.size_hint().unwrap_or(0).max(4), str_ty, self.json_ty);
                let r_map = self.w.push_root(m);
                let k_val = self.w.alloc_string_val(&first_key);
                let r_key = self.w.push_root(k_val);
                let first_val = match map.next_value_seed(StreamDynamicJsonSeed {
                    w: self.w,
                    json_ty: self.json_ty,
                    depth: self.depth + 1,
                    side_err: self.side_err,
                }) {
                    Ok(v) => v,
                    Err(e) => {
                        self.w.pop_roots_to(mark);
                        return Err(e);
                    }
                };
                let cur_map = self.w.get_root(r_map);
                let cur_key = self.w.get_root(r_key);
                unsafe { map_set(self.w, cur_map, cur_key, first_val) };
                self.w.pop_roots_to(r_map + 1);
                r_map
            }
        };

        loop {
            let next_k = match map.next_key_seed(BorrowedStrSeed) {
                Ok(Some(k)) => k,
                Ok(None) => break,
                Err(e) => {
                    self.w.pop_roots_to(mark);
                    return Err(e);
                }
            };
            let kv = self.w.alloc_string_val(&next_k);
            let rk = self.w.push_root(kv);
            let vv = match map.next_value_seed(StreamDynamicJsonSeed {
                w: self.w,
                json_ty: self.json_ty,
                depth: self.depth + 1,
                side_err: self.side_err,
            }) {
                Ok(v) => v,
                Err(e) => {
                    self.w.pop_roots_to(mark);
                    return Err(e);
                }
            };
            let cm = self.w.get_root(r_map);
            let ck = self.w.get_root(rk);
            unsafe { map_set(self.w, cm, ck, vv) };
            self.w.pop_roots_to(r_map + 1);
        }

        let out = self.w.get_root(r_map);
        self.w.pop_roots_to(mark);
        Ok(out)
    }
}

/// Resolved target kind for direct streaming deserialization.
enum DirectTarget<'a> {
    DynamicJson,
    Null,
    Bool,
    Int,
    Bigint,
    Float,
    String,
    Optional(JsonTy<'a>),
    List(JsonTy<'a>),
    Map { key: JsonTy<'a>, value: JsonTy<'a> },
    Enum(ThinPtr<EnumObject>),
    EnumVariant(ThinPtr<EnumObject>, &'a str),
    Class(ThinPtr<ClassObject>, Vec<RealizedTy<TypeHead>>),
    Fallback,
}

fn is_null_ty(ty: JsonTy<'_>, type_args: &[RealizedTy<TypeHead>]) -> bool {
    match ty {
        JsonTy::Realized(RealizedTy::Null) | JsonTy::Template(TyTemplate::Null) => true,
        JsonTy::Template(TyTemplate::TypeArgRef(idx)) => {
            matches!(type_args.get(*idx as usize), Some(RealizedTy::Null))
        }
        _ => false,
    }
}

fn resolve_direct_target<'a>(
    w: &OSWorker,
    ty: JsonTy<'a>,
    type_args: &'a [RealizedTy<TypeHead>],
    depth: usize,
) -> (DirectTarget<'a>, usize) {
    resolve_direct_target_inner(w, ty, type_args, depth, 0)
}

fn resolve_direct_target_inner<'a>(
    w: &OSWorker,
    ty: JsonTy<'a>,
    type_args: &'a [RealizedTy<TypeHead>],
    depth: usize,
    alias_steps: usize,
) -> (DirectTarget<'a>, usize) {
    if depth >= MAX_RECURSION_DEPTH || alias_steps >= 64 {
        return (DirectTarget::Fallback, depth);
    }
    match ty {
        JsonTy::Dynamic => (DirectTarget::DynamicJson, depth),
        JsonTy::Realized(rt) => match rt {
            RealizedTy::Unknown => (DirectTarget::DynamicJson, depth),
            RealizedTy::Null => (DirectTarget::Null, depth),
            RealizedTy::Bool => (DirectTarget::Bool, depth),
            RealizedTy::Int => (DirectTarget::Int, depth),
            RealizedTy::Bigint => (DirectTarget::Bigint, depth),
            RealizedTy::Float => (DirectTarget::Float, depth),
            RealizedTy::String => (DirectTarget::String, depth),
            RealizedTy::List(elem) => (DirectTarget::List(JsonTy::Realized(elem)), depth),
            RealizedTy::Map { key, value } => {
                if crate::json::check_map_key_type_decodable(w, JsonTy::Realized(key), type_args)
                    .is_err()
                {
                    (DirectTarget::Fallback, depth)
                } else {
                    (
                        DirectTarget::Map {
                            key: JsonTy::Realized(key),
                            value: JsonTy::Realized(value),
                        },
                        depth,
                    )
                }
            }
            RealizedTy::Enum(head) => (
                DirectTarget::Enum(unsafe { head.declaration().cast::<EnumObject>() }),
                depth,
            ),
            RealizedTy::EnumVariant(head, name) => (
                DirectTarget::EnumVariant(
                    unsafe { head.declaration().cast::<EnumObject>() },
                    name.as_str(),
                ),
                depth,
            ),
            RealizedTy::Class(head, args) => (
                DirectTarget::Class(
                    unsafe { head.declaration().cast::<ClassObject>() },
                    args.to_vec(),
                ),
                depth,
            ),
            RealizedTy::Union(members) if members.len() == 2 => {
                let a = JsonTy::Realized(&members[0]);
                let b = JsonTy::Realized(&members[1]);
                if is_null_ty(a, type_args) && !is_null_ty(b, type_args) {
                    (DirectTarget::Optional(b), depth)
                } else if is_null_ty(b, type_args) && !is_null_ty(a, type_args) {
                    (DirectTarget::Optional(a), depth)
                } else {
                    (DirectTarget::Fallback, depth)
                }
            }
            RealizedTy::TypeAlias(head) => {
                if json_alias_head(w).is_some_and(|jh| jh == *head) {
                    return (DirectTarget::DynamicJson, depth);
                }
                let alias: &'a TypeAliasObject =
                    unsafe { &*head.declaration().addr().as_ptr().cast::<TypeAliasObject>() };
                resolve_direct_target_inner(
                    w,
                    JsonTy::Realized(&alias.definition),
                    &[],
                    depth,
                    alias_steps + 1,
                )
            }
            _ => (DirectTarget::Fallback, depth),
        },
        JsonTy::Template(tt) => match tt {
            TyTemplate::Unknown => (DirectTarget::DynamicJson, depth),
            TyTemplate::Null => (DirectTarget::Null, depth),
            TyTemplate::Bool => (DirectTarget::Bool, depth),
            TyTemplate::Int => (DirectTarget::Int, depth),
            TyTemplate::Bigint => (DirectTarget::Bigint, depth),
            TyTemplate::Float => (DirectTarget::Float, depth),
            TyTemplate::String => (DirectTarget::String, depth),
            TyTemplate::TypeArgRef(idx) => match type_args.get(*idx as usize) {
                Some(rt) => resolve_direct_target_inner(
                    w,
                    JsonTy::Realized(rt),
                    &[],
                    depth,
                    alias_steps + 1,
                ),
                None => (DirectTarget::Fallback, depth),
            },
            TyTemplate::List(elem) => (DirectTarget::List(JsonTy::Template(elem)), depth),
            TyTemplate::Map { key, value } => {
                if crate::json::check_map_key_type_decodable(w, JsonTy::Template(key), type_args)
                    .is_err()
                {
                    (DirectTarget::Fallback, depth)
                } else {
                    (
                        DirectTarget::Map {
                            key: JsonTy::Template(key),
                            value: JsonTy::Template(value),
                        },
                        depth,
                    )
                }
            }
            TyTemplate::Enum(head) => (
                DirectTarget::Enum(unsafe { head.declaration().cast::<EnumObject>() }),
                depth,
            ),
            TyTemplate::EnumVariant(head, name) => (
                DirectTarget::EnumVariant(
                    unsafe { head.declaration().cast::<EnumObject>() },
                    name.as_str(),
                ),
                depth,
            ),
            TyTemplate::Class(head, args) => {
                let realized_args: Vec<RealizedTy<TypeHead>> = args
                    .iter()
                    .map(|a| substitute_template_ty(w, a, type_args))
                    .collect();
                (
                    DirectTarget::Class(
                        unsafe { head.declaration().cast::<ClassObject>() },
                        realized_args,
                    ),
                    depth,
                )
            }
            TyTemplate::Union(members) if members.len() == 2 => {
                let a = JsonTy::Template(&members[0]);
                let b = JsonTy::Template(&members[1]);
                if is_null_ty(a, type_args) && !is_null_ty(b, type_args) {
                    (DirectTarget::Optional(b), depth)
                } else if is_null_ty(b, type_args) && !is_null_ty(a, type_args) {
                    (DirectTarget::Optional(a), depth)
                } else {
                    (DirectTarget::Fallback, depth)
                }
            }
            TyTemplate::TypeAlias(head) => {
                if json_alias_head(w).is_some_and(|jh| jh == *head) {
                    return (DirectTarget::DynamicJson, depth);
                }
                let alias: &'a TypeAliasObject =
                    unsafe { &*head.declaration().addr().as_ptr().cast::<TypeAliasObject>() };
                resolve_direct_target_inner(
                    w,
                    JsonTy::Realized(&alias.definition),
                    &[],
                    depth,
                    alias_steps + 1,
                )
            }
            _ => (DirectTarget::Fallback, depth),
        },
    }
}

struct StreamTypedSeed<'a, 't> {
    w: &'a mut OSWorker,
    ty: JsonTy<'t>,
    type_args: &'t [RealizedTy<TypeHead>],
    depth: usize,
    opts: JsonReadOpts,
    side_err: &'a mut Option<StreamSideErr>,
}

impl<'de> DeserializeSeed<'de> for StreamTypedSeed<'_, '_> {
    type Value = Value;

    fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
    where
        D: de::Deserializer<'de>,
    {
        if stack_is_low(self.w) {
            let worker = ptr::from_ref::<OSWorker>(self.w);
            return on_thread_stack(unsafe { &*worker }, || self.deserialize(deserializer));
        }
        if self.depth >= MAX_RECURSION_DEPTH {
            *self.side_err = Some(StreamSideErr::Fallback);
            return Err(de::Error::custom("depth"));
        }
        let (target, resolved_depth) =
            resolve_direct_target(self.w, self.ty, self.type_args, self.depth);
        match target {
            DirectTarget::DynamicJson => {
                let json_ty = dynamic_json_elem_type(self.w);
                StreamDynamicJsonSeed {
                    w: self.w,
                    json_ty,
                    depth: resolved_depth,
                    side_err: self.side_err,
                }
                .deserialize(deserializer)
            }
            DirectTarget::Null => deserializer.deserialize_unit(NullVisitor {
                side_err: self.side_err,
            }),
            DirectTarget::Bool => deserializer.deserialize_bool(BoolVisitor {
                side_err: self.side_err,
            }),
            DirectTarget::Int => deserializer.deserialize_any(IntVisitor {
                side_err: self.side_err,
            }),
            DirectTarget::Bigint => deserializer.deserialize_any(BigintVisitor {
                w: self.w,
                side_err: self.side_err,
            }),
            DirectTarget::Float => deserializer.deserialize_any(FloatVisitor {
                side_err: self.side_err,
            }),
            DirectTarget::String => deserializer.deserialize_str(StringVisitor {
                w: self.w,
                side_err: self.side_err,
            }),
            DirectTarget::Optional(inner) => deserializer.deserialize_option(OptionVisitor {
                w: self.w,
                inner,
                type_args: self.type_args,
                depth: resolved_depth,
                opts: self.opts,
                side_err: self.side_err,
            }),
            DirectTarget::List(elem_ty) => deserializer.deserialize_seq(ListVisitor {
                w: self.w,
                elem_ty,
                type_args: self.type_args,
                depth: resolved_depth,
                opts: self.opts,
                side_err: self.side_err,
            }),
            DirectTarget::Map { key, value } => deserializer.deserialize_map(MapVisitor {
                w: self.w,
                key_ty: key,
                val_ty: value,
                type_args: self.type_args,
                depth: resolved_depth,
                opts: self.opts,
                side_err: self.side_err,
            }),
            DirectTarget::Enum(en) => {
                if !self.opts.skip_top_custom_hook
                    && !self.opts.structural_only
                    && unsafe { resolve_custom_enum_from_json_hook(self.w, en) }.is_some()
                {
                    *self.side_err = Some(StreamSideErr::Fallback);
                    return Err(de::Error::custom("fallback on custom enum FromJson hook"));
                }
                deserializer.deserialize_str(EnumVisitor {
                    en,
                    expected_variant: None,
                    aliased: self.opts.aliased,
                    side_err: self.side_err,
                })
            }
            DirectTarget::EnumVariant(en, name) => deserializer.deserialize_str(EnumVisitor {
                en,
                expected_variant: Some(name),
                aliased: self.opts.aliased,
                side_err: self.side_err,
            }),
            DirectTarget::Class(class, child_type_args) => {
                let cls_ref = unsafe { class.as_ref() };
                if (!self.opts.skip_top_custom_hook
                    && unsafe { resolve_custom_from_json_hook(self.w, class, &child_type_args) }
                        .is_some())
                    || cls_ref.kind().contains(ClassKind::RUST)
                {
                    *self.side_err = Some(StreamSideErr::Fallback);
                    return Err(de::Error::custom("fallback"));
                }
                deserializer.deserialize_map(ClassVisitor {
                    w: self.w,
                    class,
                    child_type_args,
                    depth: resolved_depth,
                    opts: self.opts,
                    side_err: self.side_err,
                })
            }
            DirectTarget::Fallback => {
                *self.side_err = Some(StreamSideErr::Fallback);
                Err(de::Error::custom("fallback"))
            }
        }
    }
}

struct NullVisitor<'a> {
    side_err: &'a mut Option<StreamSideErr>,
}

impl Visitor<'_> for NullVisitor<'_> {
    type Value = Value;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("null")
    }
    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::NULL)
    }
    fn visit_none<E>(self) -> Result<Value, E> {
        Ok(Value::NULL)
    }
    fn visit_bool<E: de::Error>(self, _: bool) -> Result<Value, E> {
        *self.side_err = Some(StreamSideErr::Fallback);
        Err(E::custom("mismatch"))
    }
}

struct BoolVisitor<'a> {
    side_err: &'a mut Option<StreamSideErr>,
}

impl Visitor<'_> for BoolVisitor<'_> {
    type Value = Value;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("bool")
    }
    fn visit_bool<E>(self, v: bool) -> Result<Value, E> {
        Ok(Value::boolean(v))
    }
    fn visit_unit<E: de::Error>(self) -> Result<Value, E> {
        *self.side_err = Some(StreamSideErr::Fallback);
        Err(E::custom("mismatch"))
    }
}

struct IntVisitor<'a> {
    side_err: &'a mut Option<StreamSideErr>,
}

impl<'de> Visitor<'de> for IntVisitor<'_> {
    type Value = Value;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("64-bit integer")
    }
    fn visit_i64<E>(self, v: i64) -> Result<Value, E> {
        Ok(Value::int(v))
    }
    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Value, E> {
        if let Ok(i) = i64::try_from(v) {
            Ok(Value::int(i))
        } else {
            *self.side_err = Some(StreamSideErr::Fallback);
            Err(E::custom("int overflow"))
        }
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        if let Some(KeyClass::MaybeNumberToken) = map.next_key_seed(KeyClassSeed)?
            && let Some(raw) = map.next_value_seed(StrictNumberTokenSeed)?
            && let Ok(ParsedNumber::Int(i)) = classify_number_str(&raw)
        {
            return Ok(Value::int(i));
        }
        *self.side_err = Some(StreamSideErr::Fallback);
        Err(de::Error::custom("expected int"))
    }
}

struct BigintVisitor<'a> {
    w: &'a mut OSWorker,
    side_err: &'a mut Option<StreamSideErr>,
}

impl<'de> Visitor<'de> for BigintVisitor<'_> {
    type Value = Value;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("bigint")
    }
    fn visit_i64<E>(self, v: i64) -> Result<Value, E> {
        Ok(alloc_num_bigint(self.w, &BigInt::from(v)))
    }
    fn visit_u64<E>(self, v: u64) -> Result<Value, E> {
        Ok(alloc_num_bigint(self.w, &BigInt::from(v)))
    }
    fn visit_str<E: de::Error>(self, v: &str) -> Result<Value, E> {
        if let Some(bi) = parse_decimal_bigint(v) {
            Ok(alloc_num_bigint(self.w, &bi))
        } else {
            *self.side_err = Some(StreamSideErr::Fallback);
            Err(E::custom("expected bigint"))
        }
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        if let Some(KeyClass::MaybeNumberToken) = map.next_key_seed(KeyClassSeed)?
            && let Some(raw) = map.next_value_seed(StrictNumberTokenSeed)?
        {
            match classify_number_str(&raw) {
                Ok(ParsedNumber::Int(i)) => return Ok(alloc_num_bigint(self.w, &BigInt::from(i))),
                Ok(ParsedNumber::BigInt(bi)) => return Ok(alloc_num_bigint(self.w, &bi)),
                Ok(ParsedNumber::Float(_)) | Err(_) => {}
            }
        }
        *self.side_err = Some(StreamSideErr::Fallback);
        Err(de::Error::custom("expected bigint"))
    }
}

struct FloatVisitor<'a> {
    side_err: &'a mut Option<StreamSideErr>,
}

impl<'de> Visitor<'de> for FloatVisitor<'_> {
    type Value = Value;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("float")
    }
    #[allow(clippy::cast_precision_loss)]
    fn visit_i64<E>(self, v: i64) -> Result<Value, E> {
        Ok(Value::float(v as f64))
    }
    #[allow(clippy::cast_precision_loss)]
    fn visit_u64<E>(self, v: u64) -> Result<Value, E> {
        Ok(Value::float(v as f64))
    }
    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Value, E> {
        if v.is_finite() {
            Ok(Value::float(v))
        } else {
            *self.side_err = Some(StreamSideErr::Fallback);
            Err(E::custom("non-finite float"))
        }
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        if let Some(KeyClass::MaybeNumberToken) = map.next_key_seed(KeyClassSeed)?
            && let Some(raw) = map.next_value_seed(StrictNumberTokenSeed)?
        {
            match classify_number_str(&raw) {
                #[allow(clippy::cast_precision_loss)]
                Ok(ParsedNumber::Int(i)) => return Ok(Value::float(i as f64)),
                Ok(ParsedNumber::Float(f)) => return Ok(Value::float(f)),
                Ok(ParsedNumber::BigInt(_)) => {
                    if let Ok(f) = raw.parse::<f64>()
                        && f.is_finite()
                    {
                        return Ok(Value::float(f));
                    }
                }
                Err(_) => {}
            }
        }
        *self.side_err = Some(StreamSideErr::Fallback);
        Err(de::Error::custom("expected float"))
    }
}

struct StringVisitor<'a> {
    w: &'a mut OSWorker,
    side_err: &'a mut Option<StreamSideErr>,
}

impl Visitor<'_> for StringVisitor<'_> {
    type Value = Value;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("string")
    }
    fn visit_str<E>(self, v: &str) -> Result<Value, E> {
        Ok(self.w.alloc_string_val(v))
    }
    fn visit_string<E>(self, v: String) -> Result<Value, E> {
        Ok(self.w.alloc_string_val(&v))
    }
    fn visit_unit<E: de::Error>(self) -> Result<Value, E> {
        *self.side_err = Some(StreamSideErr::Fallback);
        Err(E::custom("mismatch"))
    }
}

struct EnumVisitor<'a, 'n> {
    en: ThinPtr<EnumObject>,
    expected_variant: Option<&'n str>,
    aliased: bool,
    side_err: &'a mut Option<StreamSideErr>,
}

impl Visitor<'_> for EnumVisitor<'_, '_> {
    type Value = Value;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("enum variant string")
    }
    fn visit_str<E: de::Error>(self, v: &str) -> Result<Value, E> {
        match unsafe { parse_enum_variant_str(self.en, v, self.aliased) } {
            Ok(val) => {
                if let Some(expected) = self.expected_variant {
                    let ev = value_as_raw_ptr(val).cast::<EnumVariantObject>();
                    if unsafe { &*(*ev).name } != expected {
                        *self.side_err = Some(StreamSideErr::Fallback);
                        return Err(E::custom("enum variant mismatch"));
                    }
                }
                Ok(val)
            }
            Err(_) => {
                *self.side_err = Some(StreamSideErr::Fallback);
                Err(E::custom("unknown enum variant"))
            }
        }
    }
}

struct OptionVisitor<'a, 't> {
    w: &'a mut OSWorker,
    inner: JsonTy<'t>,
    type_args: &'t [RealizedTy<TypeHead>],
    depth: usize,
    opts: JsonReadOpts,
    side_err: &'a mut Option<StreamSideErr>,
}

impl<'de> Visitor<'de> for OptionVisitor<'_, '_> {
    type Value = Value;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("optional value")
    }
    fn visit_none<E>(self) -> Result<Value, E> {
        Ok(Value::NULL)
    }
    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::NULL)
    }
    fn visit_some<D>(self, deserializer: D) -> Result<Value, D::Error>
    where
        D: de::Deserializer<'de>,
    {
        StreamTypedSeed {
            w: self.w,
            ty: self.inner,
            type_args: self.type_args,
            depth: self.depth,
            opts: JsonReadOpts {
                aliased: self.opts.aliased,
                skip_top_custom_hook: false,
                structural_only: self.opts.structural_only,
            },
            side_err: self.side_err,
        }
        .deserialize(deserializer)
    }
}

struct ListVisitor<'a, 't> {
    w: &'a mut OSWorker,
    elem_ty: JsonTy<'t>,
    type_args: &'t [RealizedTy<TypeHead>],
    depth: usize,
    opts: JsonReadOpts,
    side_err: &'a mut Option<StreamSideErr>,
}

impl<'de> Visitor<'de> for ListVisitor<'_, '_> {
    type Value = Value;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("JSON array")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mark = self.w.root_mark();
        let elem_ty_ptr = realize_json_ty_to_type_ptr(self.w, self.elem_ty, self.type_args);
        let arr = self
            .w
            .alloc_array_val(seq.size_hint().unwrap_or(0), elem_ty_ptr);
        let r_arr = self.w.push_root(arr);
        let child_opts = JsonReadOpts {
            aliased: self.opts.aliased,
            skip_top_custom_hook: false,
            structural_only: self.opts.structural_only,
        };
        loop {
            match seq.next_element_seed(StreamTypedSeed {
                w: self.w,
                ty: self.elem_ty,
                type_args: self.type_args,
                depth: self.depth + 1,
                opts: child_opts,
                side_err: self.side_err,
            }) {
                Ok(Some(elem)) => {
                    let cur_arr = self.w.get_root(r_arr);
                    unsafe { array_push(self.w, cur_arr, elem) };
                }
                Ok(None) => break,
                Err(e) => {
                    self.w.pop_roots_to(mark);
                    return Err(e);
                }
            }
        }
        let out = self.w.get_root(r_arr);
        self.w.pop_roots_to(mark);
        Ok(out)
    }
}

struct MapVisitor<'a, 't> {
    w: &'a mut OSWorker,
    key_ty: JsonTy<'t>,
    val_ty: JsonTy<'t>,
    type_args: &'t [RealizedTy<TypeHead>],
    depth: usize,
    opts: JsonReadOpts,
    side_err: &'a mut Option<StreamSideErr>,
}

impl<'de> Visitor<'de> for MapVisitor<'_, '_> {
    type Value = Value;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("JSON object")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let Some(first_key) = map.next_key_seed(KeyClassSeed)? else {
            return Ok(alloc_typed_map(
                self.w,
                0,
                self.key_ty,
                self.val_ty,
                self.type_args,
            ));
        };
        let first_key = match first_key {
            KeyClass::MaybeNumberToken => {
                *self.side_err = Some(StreamSideErr::Fallback);
                return Err(de::Error::custom("fallback on number token key"));
            }
            KeyClass::Key(k) => k,
        };

        let mark = self.w.root_mark();
        let m = alloc_typed_map(
            self.w,
            map.size_hint().unwrap_or(0).max(4),
            self.key_ty,
            self.val_ty,
            self.type_args,
        );
        let r_map = self.w.push_root(m);
        let child_opts = JsonReadOpts {
            aliased: self.opts.aliased,
            skip_top_custom_hook: false,
            structural_only: self.opts.structural_only,
        };
        // Non-string map keys (e.g. `int`, `float`, `bigint`) can merge distinct
        // raw spellings like `"1"` and `"01"`. If a raw JSON key repeats, fall
        // back to the node path so duplicate raw keys resolve in first-key order
        // before key conversion.
        let key_is_string = matches!(
            resolve_direct_target(self.w, self.key_ty, self.type_args, self.depth + 1).0,
            DirectTarget::String
        );
        let mut seen_raw_keys: Option<HashSet<String>> = if key_is_string {
            None
        } else {
            Some(HashSet::new())
        };

        let mut insert_entry = |w: &mut OSWorker,
                                k: &str,
                                map: &mut A,
                                side_err: &mut Option<StreamSideErr>|
         -> Result<(), A::Error> {
            if let Some(ref mut seen) = seen_raw_keys
                && !seen.insert(k.to_owned())
            {
                *side_err = Some(StreamSideErr::Fallback);
                return Err(de::Error::custom("duplicate raw key in non-string map"));
            }
            let Ok(key_val) = (unsafe {
                parse_json_map_key(w, k, self.key_ty, self.type_args, self.opts.aliased)
            }) else {
                *side_err = Some(StreamSideErr::Fallback);
                return Err(de::Error::custom("map key decode failed"));
            };
            let r_key = w.push_root(key_val);
            let val_val = map.next_value_seed(StreamTypedSeed {
                w,
                ty: self.val_ty,
                type_args: self.type_args,
                depth: self.depth + 1,
                opts: child_opts,
                side_err,
            })?;
            let cm = w.get_root(r_map);
            let ck = w.get_root(r_key);
            let set = unsafe { map_set_fast(w, cm, ck, val_val) };
            if set.is_err() && !w.has_exception() {
                *side_err = Some(StreamSideErr::Fallback);
                return Err(de::Error::custom("map key has a custom hash"));
            }
            w.pop_roots_to(r_map + 1);
            Ok(())
        };

        if let Err(e) = insert_entry(self.w, &first_key, &mut map, self.side_err) {
            self.w.pop_roots_to(mark);
            return Err(e);
        }

        loop {
            let next_k = match map.next_key_seed(BorrowedStrSeed) {
                Ok(Some(k)) => k,
                Ok(None) => break,
                Err(e) => {
                    self.w.pop_roots_to(mark);
                    return Err(e);
                }
            };
            if let Err(e) = insert_entry(self.w, &next_k, &mut map, self.side_err) {
                self.w.pop_roots_to(mark);
                return Err(e);
            }
        }

        let out = self.w.get_root(r_map);
        self.w.pop_roots_to(mark);
        Ok(out)
    }
}

/// Lookup index from effective JSON key to field index for a class.
///
/// Uses a zero-allocation linear scan for small classes (`<= 16` fields) and a
/// `HashMap` for wider classes so objects with many extra keys stay $O(1)$ per
/// key instead of $O(\text{keys} \times \text{fields})$. Returns `None` if two
/// non-skipped fields resolve to the same effective JSON key (e.g. a
/// `@json.flatten` field colliding with `@json.rename`), signaling the caller
/// to fall back to the base runtime decoder.
enum ClassFieldIndex<'a> {
    Small {
        fields: &'a [ClassField],
        aliased: bool,
    },
    Indexed(HashMap<&'a str, usize>),
}

impl<'a> ClassFieldIndex<'a> {
    fn build(fields: &'a [ClassField], aliased: bool) -> Option<Self> {
        if fields
            .iter()
            .any(|f| f.attrs.json_flatten || f.attrs.json_fallback)
        {
            return None;
        }
        if fields.len() <= 16 {
            for (i, f) in fields.iter().enumerate() {
                if aliased && f.attrs.skip {
                    continue;
                }
                let k = field_json_key(f, aliased);
                for g in &fields[i + 1..] {
                    if !(aliased && g.attrs.skip) && field_json_key(g, aliased) == k {
                        return None;
                    }
                }
            }
            Some(Self::Small { fields, aliased })
        } else {
            let mut map = HashMap::with_capacity(fields.len());
            for (i, f) in fields.iter().enumerate() {
                if aliased && f.attrs.skip {
                    continue;
                }
                if map.insert(field_json_key(f, aliased), i).is_some() {
                    return None;
                }
            }
            Some(Self::Indexed(map))
        }
    }

    fn lookup(&self, key: &str) -> Option<usize> {
        match self {
            Self::Small { fields, aliased } => fields
                .iter()
                .position(|f| !(*aliased && f.attrs.skip) && field_json_key(f, *aliased) == key),
            Self::Indexed(map) => map.get(key).copied(),
        }
    }
}

struct ClassVisitor<'a> {
    w: &'a mut OSWorker,
    class: ThinPtr<ClassObject>,
    child_type_args: Vec<RealizedTy<TypeHead>>,
    depth: usize,
    opts: JsonReadOpts,
    side_err: &'a mut Option<StreamSideErr>,
}

impl<'de> Visitor<'de> for ClassVisitor<'_> {
    type Value = Value;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("JSON object for class")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let cls_ref = unsafe { self.class.as_ref() };
        let ta_count = usize::from(*cls_ref.type_args());
        let fields = cls_ref.fields();
        if fields
            .iter()
            .any(|f| f.attrs.json_flatten || f.attrs.json_fallback)
        {
            *self.side_err = Some(StreamSideErr::Fallback);
            return Err(de::Error::custom(
                "fallback on @baml.json.Flatten/@baml.json.Fallback class",
            ));
        }
        let Some(field_index) = ClassFieldIndex::build(fields, self.opts.aliased) else {
            *self.side_err = Some(StreamSideErr::Fallback);
            return Err(de::Error::custom("fallback on duplicate class JSON key"));
        };

        // Peek first key before allocating so a JSON number token (or object
        // whose first key is the internal number sentinel) falls back cleanly.
        let first_key = match map.next_key_seed(KeyClassSeed)? {
            Some(KeyClass::MaybeNumberToken) => {
                *self.side_err = Some(StreamSideErr::Fallback);
                return Err(de::Error::custom("fallback on number token key"));
            }
            Some(KeyClass::Key(k)) => Some(k),
            None => None,
        };

        let mark = self.w.root_mark();
        let inst = unsafe { self.w.alloc_instance_val(self.class) };
        let r_inst = self.w.push_root(inst);
        store_class_type_args(self.w, r_inst, ta_count, &self.child_type_args);

        let mut seen_mask: u64 = 0;
        let mut seen_extra: Vec<bool> = if fields.len() > 64 {
            vec![false; fields.len()]
        } else {
            Vec::new()
        };

        let child_opts = JsonReadOpts {
            aliased: self.opts.aliased,
            skip_top_custom_hook: false,
            structural_only: self.opts.structural_only,
        };

        let mut handle_key = |w: &mut OSWorker,
                              key: &str,
                              map: &mut A,
                              side_err: &mut Option<StreamSideErr>|
         -> Result<(), A::Error> {
            if let Some(idx) = field_index.lookup(key) {
                let field = &fields[idx];
                let field_val = map.next_value_seed(StreamTypedSeed {
                    w,
                    ty: JsonTy::Template(&field.ty),
                    type_args: &self.child_type_args,
                    depth: self.depth + 1,
                    opts: child_opts,
                    side_err,
                })?;
                let cur_raw = value_as_raw_ptr(w.get_root(r_inst));
                w.heap().store_slot(
                    w.no_gc(),
                    unsafe { &*instance_slots_ptr(cur_raw).add(ta_count + idx) },
                    field_val,
                );
                if fields.len() <= 64 {
                    seen_mask |= 1u64 << idx;
                } else {
                    seen_extra[idx] = true;
                }
            } else {
                map.next_value_seed(ValidateJsonValueSeed { side_err })?;
            }
            Ok(())
        };

        if let Some(fk) = first_key
            && let Err(e) = handle_key(self.w, &fk, &mut map, self.side_err)
        {
            self.w.pop_roots_to(mark);
            return Err(e);
        }

        loop {
            let next_k = match map.next_key_seed(BorrowedStrSeed) {
                Ok(Some(k)) => k,
                Ok(None) => break,
                Err(e) => {
                    self.w.pop_roots_to(mark);
                    return Err(e);
                }
            };
            if let Err(e) = handle_key(self.w, &next_k, &mut map, self.side_err) {
                self.w.pop_roots_to(mark);
                return Err(e);
            }
        }

        // Fill `@skip` and unseen optional fields; bail to fallback on missing required fields.
        for (i, field) in fields.iter().enumerate() {
            let was_seen = if fields.len() <= 64 {
                (seen_mask & (1u64 << i)) != 0
            } else {
                seen_extra[i]
            };
            if was_seen {
                continue;
            }
            let field_ty = JsonTy::Template(&field.ty);
            let fill_val = if self.opts.aliased && field.attrs.skip {
                let realized_fty = realize_json_ty(self.w, field_ty, &self.child_type_args);
                let mut within = Vec::new();
                let Some(empty) = empty_value_for_ty(self.w, &realized_fty, &mut within) else {
                    self.w.pop_roots_to(mark);
                    *self.side_err = Some(StreamSideErr::Fallback);
                    return Err(de::Error::custom("skip empty failed"));
                };
                empty
            } else if ty_accepts_null(self.w, field_ty, &self.child_type_args) {
                Value::NULL
            } else {
                self.w.pop_roots_to(mark);
                *self.side_err = Some(StreamSideErr::Fallback);
                return Err(de::Error::custom("missing required field"));
            };
            let cur_raw = value_as_raw_ptr(self.w.get_root(r_inst));
            self.w.heap().store_slot(
                self.w.no_gc(),
                unsafe { &*instance_slots_ptr(cur_raw).add(ta_count + i) },
                fill_val,
            );
        }

        let out = self.w.get_root(r_inst);
        self.w.pop_roots_to(mark);
        Ok(out)
    }
}

/// Streams a JSON text string directly into typed BAML GC objects via
/// `serde_json::Deserializer`, avoiding intermediate `serde_json::Value` and
/// `JsonNode` trees.
pub(crate) unsafe fn parse_json_str_direct(
    w: &mut OSWorker,
    raw: &str,
    ty: JsonTy<'_>,
    opts: JsonReadOpts,
) -> Result<Value, DirectParseErr> {
    let mut de = serde_json::Deserializer::from_str(raw);
    let mut side_err: Option<StreamSideErr> = None;
    let res = StreamTypedSeed {
        w,
        ty,
        type_args: &[],
        depth: 0,
        opts,
        side_err: &mut side_err,
    }
    .deserialize(&mut de);
    match res {
        Ok(val) => match de.end() {
            Ok(()) => Ok(val),
            Err(e) => Err(DirectParseErr::Parse(e.to_string())),
        },
        Err(e) => match side_err {
            Some(StreamSideErr::Fallback) => Err(DirectParseErr::Fallback),
            None => {
                // `serde_json` syntax errors are `ErrorCategory::Syntax | Eof | Io`;
                // `ErrorCategory::Data` is a type mismatch from `deserialize_seq`/`map`/etc.,
                // which must fall back so the full parser validates syntax before DecodeError.
                if matches!(e.classify(), serde_json::error::Category::Data) {
                    Err(DirectParseErr::Fallback)
                } else {
                    Err(DirectParseErr::Parse(e.to_string()))
                }
            }
        },
    }
}

// ============================================================================
// 3. Direct `baml.json.to<T>` decoding from BAML `json` `Value` (no `JsonNode`)
// ============================================================================

/// Outcome of direct `baml.json.to<T>` decoding without an intermediate `JsonNode`.
pub(crate) enum DirectToOutcome {
    Ok(Value),
    /// Fatal cycle error discovered with exact typed path (e.g. `.data["next"]`).
    Fatal(DecodeErr),
    /// Fall back to `JsonNode::from_baml_json` + `start_json_parse_from_node_owned`.
    Fallback,
}

/// Fast-path typed decode directly from a BAML `json` [`Value`] without cloning
/// into an intermediate Rust `JsonNode` tree.
pub(crate) unsafe fn decode_baml_val_direct(
    w: &mut OSWorker,
    val: Value,
    ty: JsonTy<'_>,
    opts: JsonReadOpts,
) -> DirectToOutcome {
    let mut active = Vec::new();
    unsafe { decode_baml_val_depth(w, val, ty, &[], 0, opts, &mut active) }
}

/// Iteratively checks `val` for cycles (with zero GC allocations, O(1) active-set
/// lookup, and NO nesting depth limit) and then clones it into a fresh BAML `json`
/// value, preserving `NaN`/`±Infinity` floats.
unsafe fn copy_baml_json_val(
    w: &mut OSWorker,
    val: Value,
    outer_active: &[usize],
) -> Result<Value, DirectToOutcome> {
    enum CheckFrame {
        Array {
            frame_mark: usize,
            r_arr: usize,
            idx: usize,
        },
        Map {
            frame_mark: usize,
            entries: Vec<(String, usize)>,
            idx: usize,
        },
    }

    enum CloneFrame {
        Array {
            r_src: usize,
            r_dst: usize,
            idx: usize,
        },
        Map {
            frame_mark: usize,
            r_dst: usize,
            r_entries: Vec<(usize, usize)>,
            idx: usize,
            r_cur_key: usize,
        },
    }

    fn unwind_cycle(frames: &[CheckFrame], mut err: DecodeErr) -> DecodeErr {
        for frame in frames.iter().rev() {
            match frame {
                CheckFrame::Array { idx, .. } => {
                    err = err.prepend_index(idx.saturating_sub(1));
                }
                CheckFrame::Map { entries, idx, .. } => {
                    err = err.prepend_key(&entries[idx.saturating_sub(1)].0);
                }
            }
        }
        err
    }

    // Pass 1: GC-rooted iterative cycle & validity check (handles 100k+ depth).
    let check_mark = w.root_mark();
    let r_root_val = w.push_root(val);
    let mut active = crate::json::RootedActiveSet::new(w, outer_active);
    let mut check_frames: Vec<CheckFrame> = Vec::new();
    let mut cur_val: Option<Value> = Some(w.get_root(r_root_val));
    let check_res: Result<(), DirectToOutcome> = loop {
        if let Some(v) = cur_val.take() {
            let v = unwrap_cells(v).unwrap_or(v);
            if v.is_null()
                || v.as_boolean().is_some()
                || v.as_int().is_some()
                || v.as_float().is_some()
            {
                // Primitive leaf — valid.
            } else {
                match unsafe { value_layout(v) } {
                    Some(
                        ObjectLayout::BigInt
                        | ObjectLayout::SmallString
                        | ObjectLayout::String
                        | ObjectLayout::StringSlice,
                    ) => {}
                    Some(ObjectLayout::Array) => {
                        let frame_mark = w.root_mark();
                        let r_arr = w.push_root(v);
                        if !active.push(w, r_arr) {
                            break Err(DirectToOutcome::Fatal(unwind_cycle(
                                &check_frames,
                                DecodeErr::fatal(CYCLIC_JSON_MSG),
                            )));
                        }
                        check_frames.push(CheckFrame::Array {
                            frame_mark,
                            r_arr,
                            idx: 0,
                        });
                    }
                    Some(ObjectLayout::Map) => {
                        let frame_mark = w.root_mark();
                        let r_m = w.push_root(v);
                        if !active.push(w, r_m) {
                            break Err(DirectToOutcome::Fatal(unwind_cycle(
                                &check_frames,
                                DecodeErr::fatal(CYCLIC_JSON_MSG),
                            )));
                        }
                        let raw_ptr = value_as_raw_ptr(w.get_root(r_m));
                        if crate::json::check_map_key_type_serializable(
                            w,
                            raw_ptr.cast::<bex2_heap_types::MapObject>(),
                        )
                        .is_err()
                        {
                            break Err(DirectToOutcome::Fallback);
                        }
                        let snapshot = unsafe { snapshot_map_entries_rooted(w, r_m) };
                        let mut seen_keys = HashSet::with_capacity(snapshot.len());
                        let mut entries = Vec::with_capacity(snapshot.len());
                        let mut bad_key = false;
                        for (ek, ev, _) in snapshot {
                            let Ok(k_str) = (unsafe { crate::json::encode_map_key_str(ek, false) })
                            else {
                                bad_key = true;
                                break;
                            };
                            if !seen_keys.insert(k_str.clone()) {
                                bad_key = true;
                                break;
                            }
                            let r_ev = w.push_root(ev);
                            entries.push((k_str, r_ev));
                        }
                        if bad_key {
                            break Err(DirectToOutcome::Fallback);
                        }
                        check_frames.push(CheckFrame::Map {
                            frame_mark,
                            entries,
                            idx: 0,
                        });
                    }
                    _ => break Err(DirectToOutcome::Fallback),
                }
            }
        }

        let Some(top) = check_frames.last_mut() else {
            break Ok(());
        };
        match top {
            CheckFrame::Array {
                frame_mark,
                r_arr,
                idx,
            } => {
                let arr_ptr = value_as_raw_ptr(w.get_root(*r_arr)).cast::<ArrayObject>();
                let (len, st) = unsafe { snapshot_array_len_and_storage(arr_ptr) };
                if *idx < len {
                    let data = unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
                    let next = unsafe { (*data.add(*idx)).get_relaxed() };
                    *idx += 1;
                    cur_val = Some(next);
                } else {
                    let pop_mark = *frame_mark;
                    check_frames.pop();
                    active.pop(w);
                    w.pop_roots_to(pop_mark);
                }
            }
            CheckFrame::Map {
                frame_mark,
                entries,
                idx,
            } => {
                if *idx < entries.len() {
                    let next = w.get_root(entries[*idx].1);
                    *idx += 1;
                    cur_val = Some(next);
                } else {
                    let pop_mark = *frame_mark;
                    check_frames.pop();
                    active.pop(w);
                    w.pop_roots_to(pop_mark);
                }
            }
        }
    };
    let val = w.get_root(r_root_val);
    w.pop_roots_to(check_mark);
    check_res?;

    // Pass 2: Iterative deep clone into fresh `json[]` / `map<string, json>` containers.
    let json_ty = dynamic_json_elem_type(w);
    let str_ty = w.sentinels().string_type;
    let mark = w.root_mark();
    let mut clone_frames: Vec<CloneFrame> = Vec::new();
    let mut cur_src: Option<Value> = Some(val);
    let mut cur_out: Option<Value> = None;

    let result = loop {
        if let Some(src) = cur_src.take() {
            let src = unwrap_cells(src).unwrap_or(src);
            if src.is_null()
                || src.as_boolean().is_some()
                || src.as_int().is_some()
                || src.as_float().is_some()
            {
                cur_out = Some(src);
            } else {
                match unsafe { value_layout(src) } {
                    Some(
                        ObjectLayout::BigInt
                        | ObjectLayout::SmallString
                        | ObjectLayout::String
                        | ObjectLayout::StringSlice,
                    ) => {
                        cur_out = Some(src);
                    }
                    Some(ObjectLayout::Array) => {
                        let r_src = w.push_root(src);
                        let (len, _) = unsafe {
                            snapshot_array_len_and_storage(
                                value_as_raw_ptr(w.get_root(r_src)).cast::<ArrayObject>(),
                            )
                        };
                        let dst = w.alloc_array_val(len, json_ty);
                        let r_dst = w.push_root(dst);
                        clone_frames.push(CloneFrame::Array {
                            r_src,
                            r_dst,
                            idx: 0,
                        });
                    }
                    Some(ObjectLayout::Map) => {
                        let frame_mark = w.root_mark();
                        let r_src = w.push_root(src);
                        let snapshot = unsafe { snapshot_map_entries_rooted(w, r_src) };
                        let raw_roots: Vec<(usize, usize)> = snapshot
                            .into_iter()
                            .map(|(ek, ev, _)| (w.push_root(ek), w.push_root(ev)))
                            .collect();
                        let mut r_entries = Vec::with_capacity(raw_roots.len());
                        for (r_ek, r_ev) in raw_roots {
                            let k_str =
                                unsafe { crate::json::encode_map_key_str(w.get_root(r_ek), false) }
                                    .unwrap_or_default();
                            let k_val = w.alloc_string_val(&k_str);
                            let r_k = w.push_root(k_val);
                            r_entries.push((r_k, r_ev));
                        }
                        let dst = w.alloc_map_val(r_entries.len(), str_ty, json_ty);
                        let r_dst = w.push_root(dst);
                        clone_frames.push(CloneFrame::Map {
                            frame_mark,
                            r_dst,
                            r_entries,
                            idx: 0,
                            r_cur_key: 0,
                        });
                    }
                    _ => {
                        w.pop_roots_to(mark);
                        return Err(DirectToOutcome::Fallback);
                    }
                }
            }
        }

        if let Some(out_v) = cur_out.take() {
            match clone_frames.last_mut() {
                None => break out_v,
                Some(CloneFrame::Array { r_dst, .. }) => {
                    let dst = w.get_root(*r_dst);
                    unsafe { array_push(w, dst, out_v) };
                }
                Some(CloneFrame::Map {
                    r_dst, r_cur_key, ..
                }) => {
                    let dst = w.get_root(*r_dst);
                    let key = w.get_root(*r_cur_key);
                    unsafe { map_set(w, dst, key, out_v) };
                }
            }
        }

        let Some(top) = clone_frames.last_mut() else {
            unreachable!("root value returned above");
        };
        match top {
            CloneFrame::Array { r_src, r_dst, idx } => {
                let src_arr = value_as_raw_ptr(w.get_root(*r_src)).cast::<ArrayObject>();
                let (len, st) = unsafe { snapshot_array_len_and_storage(src_arr) };
                if *idx < len {
                    let data = unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
                    let elem = unsafe { (*data.add(*idx)).get_relaxed() };
                    *idx += 1;
                    cur_src = Some(elem);
                } else {
                    let finished = w.get_root(*r_dst);
                    let pop_to = *r_src;
                    clone_frames.pop();
                    w.pop_roots_to(pop_to);
                    cur_out = Some(finished);
                }
            }
            CloneFrame::Map {
                frame_mark,
                r_dst,
                r_entries,
                idx,
                r_cur_key,
            } => {
                if *idx < r_entries.len() {
                    let (rk, rv) = r_entries[*idx];
                    *idx += 1;
                    *r_cur_key = rk;
                    cur_src = Some(w.get_root(rv));
                } else {
                    let finished = w.get_root(*r_dst);
                    let pop_to = *frame_mark;
                    clone_frames.pop();
                    w.pop_roots_to(pop_to);
                    cur_out = Some(finished);
                }
            }
        }
    };

    w.pop_roots_to(mark);
    Ok(result)
}

#[allow(clippy::too_many_lines)]
unsafe fn decode_baml_val_depth(
    w: &mut OSWorker,
    val: Value,
    ty: JsonTy<'_>,
    type_args: &[RealizedTy<TypeHead>],
    depth: usize,
    opts: JsonReadOpts,
    active: &mut Vec<usize>,
) -> DirectToOutcome {
    if stack_is_low(w) {
        let worker = ptr::from_mut(w);
        return on_thread_stack(w, || unsafe {
            decode_baml_val_depth(&mut *worker, val, ty, type_args, depth, opts, active)
        });
    }
    if depth > MAX_RECURSION_DEPTH {
        return DirectToOutcome::Fallback;
    }
    let val = unwrap_cells(val).unwrap_or(val);
    let (target, resolved_depth) = resolve_direct_target(w, ty, type_args, depth);
    match target {
        DirectTarget::DynamicJson => match unsafe { copy_baml_json_val(w, val, active) } {
            Ok(v) => DirectToOutcome::Ok(v),
            Err(outcome) => outcome,
        },
        DirectTarget::Null => {
            if val.is_null() {
                DirectToOutcome::Ok(Value::NULL)
            } else {
                DirectToOutcome::Fallback
            }
        }
        DirectTarget::Bool => val.as_boolean().map_or(DirectToOutcome::Fallback, |b| {
            DirectToOutcome::Ok(Value::boolean(b))
        }),
        DirectTarget::Int => {
            if let Some(i) = val.as_int() {
                DirectToOutcome::Ok(Value::int(i))
            } else if unsafe { value_layout(val) } == Some(ObjectLayout::BigInt) {
                let bi = unsafe { bigint_to_num(val) };
                i64::try_from(&bi)
                    .ok()
                    .map_or(DirectToOutcome::Fallback, |i| {
                        DirectToOutcome::Ok(Value::int(i))
                    })
            } else {
                DirectToOutcome::Fallback
            }
        }
        DirectTarget::Bigint => {
            if let Some(i) = val.as_int() {
                DirectToOutcome::Ok(alloc_num_bigint(w, &BigInt::from(i)))
            } else if unsafe { value_layout(val) } == Some(ObjectLayout::BigInt) {
                DirectToOutcome::Ok(val)
            } else if let Some(s) = unsafe { read_str(val) } {
                parse_decimal_bigint(s).map_or(DirectToOutcome::Fallback, |bi| {
                    DirectToOutcome::Ok(alloc_num_bigint(w, &bi))
                })
            } else {
                DirectToOutcome::Fallback
            }
        }
        DirectTarget::Float => {
            if let Some(f) = val.as_float() {
                DirectToOutcome::Ok(Value::float(f))
            } else {
                #[allow(clippy::cast_precision_loss)]
                val.as_int().map_or(DirectToOutcome::Fallback, |i| {
                    DirectToOutcome::Ok(Value::float(i as f64))
                })
            }
        }
        DirectTarget::String => {
            if matches!(
                unsafe { value_layout(val) },
                Some(ObjectLayout::SmallString | ObjectLayout::String | ObjectLayout::StringSlice)
            ) {
                DirectToOutcome::Ok(val)
            } else {
                DirectToOutcome::Fallback
            }
        }
        DirectTarget::Optional(inner) => {
            if val.is_null() {
                DirectToOutcome::Ok(Value::NULL)
            } else {
                let inner_opts = JsonReadOpts {
                    aliased: opts.aliased,
                    skip_top_custom_hook: false,
                    structural_only: opts.structural_only,
                };
                unsafe {
                    decode_baml_val_depth(
                        w,
                        val,
                        inner,
                        type_args,
                        resolved_depth,
                        inner_opts,
                        active,
                    )
                }
            }
        }
        DirectTarget::Enum(en) => {
            if !opts.skip_top_custom_hook
                && !opts.structural_only
                && unsafe { resolve_custom_enum_from_json_hook(w, en) }.is_some()
            {
                return DirectToOutcome::Fallback;
            }
            let Some(s) = (unsafe { read_str(val) }) else {
                return DirectToOutcome::Fallback;
            };
            unsafe { parse_enum_variant_str(en, s, opts.aliased) }
                .ok()
                .map_or(DirectToOutcome::Fallback, DirectToOutcome::Ok)
        }
        DirectTarget::EnumVariant(en, expected) => {
            let Some(s) = (unsafe { read_str(val) }) else {
                return DirectToOutcome::Fallback;
            };
            let Ok(ev_val) = (unsafe { parse_enum_variant_str(en, s, opts.aliased) }) else {
                return DirectToOutcome::Fallback;
            };
            let ev = value_as_raw_ptr(ev_val).cast::<EnumVariantObject>();
            if unsafe { &*(*ev).name } == expected {
                DirectToOutcome::Ok(ev_val)
            } else {
                DirectToOutcome::Fallback
            }
        }
        DirectTarget::List(elem_ty) => {
            if unsafe { value_layout(val) } != Some(ObjectLayout::Array) {
                return DirectToOutcome::Fallback;
            }
            let raw = value_as_raw_ptr(val);
            if active
                .iter()
                .any(|&r| value_as_raw_ptr(w.get_root(r)) == raw)
            {
                return DirectToOutcome::Fatal(DecodeErr::fatal(CYCLIC_JSON_MSG));
            }
            let mark = w.root_mark();
            let r_src = w.push_root(val);
            active.push(r_src);
            let cur_src = value_as_raw_ptr(w.get_root(r_src)).cast::<ArrayObject>();
            let (init_len, _) = unsafe { snapshot_array_len_and_storage(cur_src) };
            let elem_ty_ptr = realize_json_ty_to_type_ptr(w, elem_ty, type_args);
            let dst = w.alloc_array_val(init_len, elem_ty_ptr);
            let r_dst = w.push_root(dst);
            let child_opts = JsonReadOpts {
                aliased: opts.aliased,
                skip_top_custom_hook: false,
                structural_only: opts.structural_only,
            };
            let mut i = 0usize;
            loop {
                let src_arr = value_as_raw_ptr(w.get_root(r_src)).cast::<ArrayObject>();
                let (cur_len, st) = unsafe { snapshot_array_len_and_storage(src_arr) };
                if i >= cur_len {
                    break;
                }
                let data = unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
                let elem = unsafe { (*data.add(i)).get_relaxed() };
                let dec = match unsafe {
                    decode_baml_val_depth(
                        w,
                        elem,
                        elem_ty,
                        type_args,
                        resolved_depth + 1,
                        child_opts,
                        active,
                    )
                } {
                    DirectToOutcome::Ok(v) => v,
                    DirectToOutcome::Fatal(e) => {
                        active.pop();
                        w.pop_roots_to(mark);
                        return DirectToOutcome::Fatal(e.prepend_index(i));
                    }
                    DirectToOutcome::Fallback => {
                        active.pop();
                        w.pop_roots_to(mark);
                        return DirectToOutcome::Fallback;
                    }
                };
                let cur_dst = w.get_root(r_dst);
                unsafe { array_push(w, cur_dst, dec) };
                i += 1;
            }
            let out = w.get_root(r_dst);
            active.pop();
            w.pop_roots_to(mark);
            DirectToOutcome::Ok(out)
        }
        DirectTarget::Map {
            key: key_ty,
            value: val_ty,
        } => {
            if unsafe { value_layout(val) } != Some(ObjectLayout::Map) {
                return DirectToOutcome::Fallback;
            }
            let raw = value_as_raw_ptr(val);
            if active
                .iter()
                .any(|&r| value_as_raw_ptr(w.get_root(r)) == raw)
            {
                return DirectToOutcome::Fatal(DecodeErr::fatal(CYCLIC_JSON_MSG));
            }
            if crate::json::check_map_key_type_decodable(w, key_ty, type_args).is_err()
                || crate::json::check_map_key_type_serializable(
                    w,
                    raw.cast::<bex2_heap_types::MapObject>(),
                )
                .is_err()
            {
                return DirectToOutcome::Fallback;
            }
            let mark = w.root_mark();
            let r_src = w.push_root(val);
            active.push(r_src);
            let snapshot = unsafe { snapshot_map_entries_rooted(w, r_src) };
            let mut rooted = Vec::with_capacity(snapshot.len());
            for (k, v, _) in snapshot {
                rooted.push((w.push_root(k), w.push_root(v)));
            }
            let dst = alloc_typed_map(w, rooted.len(), key_ty, val_ty, type_args);
            let r_dst = w.push_root(dst);
            let child_opts = JsonReadOpts {
                aliased: opts.aliased,
                skip_top_custom_hook: false,
                structural_only: opts.structural_only,
            };
            let key_is_string = matches!(
                resolve_direct_target(w, key_ty, type_args, resolved_depth + 1).0,
                DirectTarget::String
            );
            for (rk, rv) in rooted {
                let entry_mark = w.root_mark();
                let kv = w.get_root(rk);
                let Some(k_str) = (unsafe { read_str(kv) }) else {
                    active.pop();
                    w.pop_roots_to(mark);
                    return DirectToOutcome::Fallback;
                };
                let k_owned = k_str.to_owned();
                let key_root = if key_is_string {
                    rk
                } else {
                    let Ok(parsed_k) = (unsafe {
                        parse_json_map_key(w, &k_owned, key_ty, type_args, opts.aliased)
                    }) else {
                        active.pop();
                        w.pop_roots_to(mark);
                        return DirectToOutcome::Fallback;
                    };
                    w.push_root(parsed_k)
                };
                let vv = w.get_root(rv);
                let dec_v = match unsafe {
                    decode_baml_val_depth(
                        w,
                        vv,
                        val_ty,
                        type_args,
                        resolved_depth + 1,
                        child_opts,
                        active,
                    )
                } {
                    DirectToOutcome::Ok(v) => v,
                    DirectToOutcome::Fatal(e) => {
                        active.pop();
                        w.pop_roots_to(mark);
                        return DirectToOutcome::Fatal(e.prepend_key(&k_owned));
                    }
                    DirectToOutcome::Fallback => {
                        active.pop();
                        w.pop_roots_to(mark);
                        return DirectToOutcome::Fallback;
                    }
                };
                let cur_dst = w.get_root(r_dst);
                let cur_key = w.get_root(key_root);
                let set = unsafe { map_set_fast(w, cur_dst, cur_key, dec_v) };
                if set.is_err() && !w.has_exception() {
                    active.pop();
                    w.pop_roots_to(mark);
                    return DirectToOutcome::Fallback;
                }
                w.pop_roots_to(entry_mark);
            }
            let out = w.get_root(r_dst);
            active.pop();
            w.pop_roots_to(mark);
            DirectToOutcome::Ok(out)
        }
        DirectTarget::Class(class, child_type_args) => {
            if unsafe { value_layout(val) } != Some(ObjectLayout::Map) {
                return DirectToOutcome::Fallback;
            }
            let cls_ref = unsafe { class.as_ref() };
            if (!opts.skip_top_custom_hook
                && !opts.structural_only
                && unsafe { resolve_custom_from_json_hook(w, class, &child_type_args) }.is_some())
                || cls_ref.kind().contains(ClassKind::RUST)
            {
                return DirectToOutcome::Fallback;
            }
            let raw = value_as_raw_ptr(val);
            if active
                .iter()
                .any(|&r| value_as_raw_ptr(w.get_root(r)) == raw)
            {
                return DirectToOutcome::Fatal(DecodeErr::fatal(CYCLIC_JSON_MSG));
            }
            let mark = w.root_mark();
            let r_src = w.push_root(val);
            active.push(r_src);
            let snapshot = unsafe { snapshot_map_entries_rooted(w, r_src) };
            let mut rooted = Vec::with_capacity(snapshot.len());
            for (k, v, _) in snapshot {
                if !matches!(
                    unsafe { value_layout(k) },
                    Some(
                        ObjectLayout::SmallString
                            | ObjectLayout::String
                            | ObjectLayout::StringSlice
                    )
                ) {
                    active.pop();
                    w.pop_roots_to(mark);
                    return DirectToOutcome::Fallback;
                }
                rooted.push((w.push_root(k), w.push_root(v)));
            }

            let ta_count = usize::from(*cls_ref.type_args());
            let fields = cls_ref.fields();
            let Some(field_index) = ClassFieldIndex::build(fields, opts.aliased) else {
                active.pop();
                w.pop_roots_to(mark);
                return DirectToOutcome::Fallback;
            };
            let inst = unsafe { w.alloc_instance_val(class) };
            let r_inst = w.push_root(inst);
            store_class_type_args(w, r_inst, ta_count, &child_type_args);

            let child_opts = JsonReadOpts {
                aliased: opts.aliased,
                skip_top_custom_hook: false,
                structural_only: opts.structural_only,
            };

            let mut seen_mask: u64 = 0;
            let mut seen_extra: Vec<bool> = if fields.len() > 64 {
                vec![false; fields.len()]
            } else {
                Vec::new()
            };

            for (rk, rv) in rooted {
                let k_val = w.get_root(rk);
                let Some(key_str) = (unsafe { read_str(k_val) }) else {
                    active.pop();
                    w.pop_roots_to(mark);
                    return DirectToOutcome::Fallback;
                };
                if let Some(idx) = field_index.lookup(key_str) {
                    let key_owned = key_str.to_owned();
                    let field = &fields[idx];
                    let vv = w.get_root(rv);
                    let field_val = match unsafe {
                        decode_baml_val_depth(
                            w,
                            vv,
                            JsonTy::Template(&field.ty),
                            &child_type_args,
                            resolved_depth + 1,
                            child_opts,
                            active,
                        )
                    } {
                        DirectToOutcome::Ok(v) => v,
                        DirectToOutcome::Fatal(e) => {
                            active.pop();
                            w.pop_roots_to(mark);
                            return DirectToOutcome::Fatal(e.prepend_field(&key_owned));
                        }
                        DirectToOutcome::Fallback => {
                            active.pop();
                            w.pop_roots_to(mark);
                            return DirectToOutcome::Fallback;
                        }
                    };
                    let cur_raw = value_as_raw_ptr(w.get_root(r_inst));
                    w.heap().store_slot(
                        w.no_gc(),
                        unsafe { &*instance_slots_ptr(cur_raw).add(ta_count + idx) },
                        field_val,
                    );
                    if fields.len() <= 64 {
                        seen_mask |= 1u64 << idx;
                    } else {
                        seen_extra[idx] = true;
                    }
                } else if !unsafe {
                    validate_baml_json_acyclic(w, w.get_root(rv), resolved_depth + 1, active)
                } {
                    active.pop();
                    w.pop_roots_to(mark);
                    return DirectToOutcome::Fallback;
                }
            }

            for (i, field) in fields.iter().enumerate() {
                let was_seen = if fields.len() <= 64 {
                    (seen_mask & (1u64 << i)) != 0
                } else {
                    seen_extra[i]
                };
                if was_seen {
                    continue;
                }
                let field_ty = JsonTy::Template(&field.ty);
                let fill_val = if opts.aliased && field.attrs.skip {
                    let realized_fty = realize_json_ty(w, field_ty, &child_type_args);
                    let mut within = Vec::new();
                    let Some(empty) = empty_value_for_ty(w, &realized_fty, &mut within) else {
                        active.pop();
                        w.pop_roots_to(mark);
                        return DirectToOutcome::Fallback;
                    };
                    empty
                } else if ty_accepts_null(w, field_ty, &child_type_args) {
                    Value::NULL
                } else {
                    active.pop();
                    w.pop_roots_to(mark);
                    return DirectToOutcome::Fallback;
                };
                let cur_raw = value_as_raw_ptr(w.get_root(r_inst));
                w.heap().store_slot(
                    w.no_gc(),
                    unsafe { &*instance_slots_ptr(cur_raw).add(ta_count + i) },
                    fill_val,
                );
            }

            let out = w.get_root(r_inst);
            active.pop();
            w.pop_roots_to(mark);
            DirectToOutcome::Ok(out)
        }
        DirectTarget::Fallback => DirectToOutcome::Fallback,
    }
}

/// Validates that an ignored BAML `json` subtree contains no reference cycles,
/// exceeds no recursion limit, and uses only valid JSON value layouts (matching
/// `JsonNode::from_baml_json`), without allocating any BAML GC objects.
unsafe fn validate_baml_json_acyclic(
    w: &mut OSWorker,
    val: Value,
    depth: usize,
    active: &mut Vec<usize>,
) -> bool {
    if stack_is_low(w) {
        let worker = ptr::from_mut(w);
        return on_thread_stack(w, || unsafe {
            validate_baml_json_acyclic(&mut *worker, val, depth, active)
        });
    }
    if depth >= MAX_RECURSION_DEPTH {
        return false;
    }
    let val = unwrap_cells(val).unwrap_or(val);
    if val.is_null() || val.as_boolean().is_some() || val.as_int().is_some() {
        return true;
    }
    if let Some(f) = val.as_float() {
        return f.is_finite();
    }
    match unsafe { value_layout(val) } {
        Some(
            ObjectLayout::SmallString
            | ObjectLayout::String
            | ObjectLayout::StringSlice
            | ObjectLayout::BigInt,
        ) => true,
        Some(ObjectLayout::Array) => {
            let raw = value_as_raw_ptr(val);
            if active
                .iter()
                .any(|&r| value_as_raw_ptr(w.get_root(r)) == raw)
            {
                return false;
            }
            let mark = w.root_mark();
            let r_arr = w.push_root(val);
            active.push(r_arr);
            let mut i = 0usize;
            loop {
                let arr_ptr = value_as_raw_ptr(w.get_root(r_arr)).cast::<ArrayObject>();
                let (len, st) = unsafe { snapshot_array_len_and_storage(arr_ptr) };
                if i >= len {
                    break;
                }
                let data = unsafe { array_storage_data_ptr(st.addr().as_ptr().cast::<u8>()) };
                let elem = unsafe { (*data.add(i)).get_relaxed() };
                if !unsafe { validate_baml_json_acyclic(w, elem, depth + 1, active) } {
                    active.pop();
                    w.pop_roots_to(mark);
                    return false;
                }
                i += 1;
            }
            active.pop();
            w.pop_roots_to(mark);
            true
        }
        Some(ObjectLayout::Map) => {
            let raw = value_as_raw_ptr(val);
            if active
                .iter()
                .any(|&r| value_as_raw_ptr(w.get_root(r)) == raw)
            {
                return false;
            }
            let mark = w.root_mark();
            let r_map = w.push_root(val);
            active.push(r_map);
            let snapshot = unsafe { snapshot_map_entries_rooted(w, r_map) };
            let mut rooted = Vec::with_capacity(snapshot.len());
            for (k, v, _) in snapshot {
                if !matches!(
                    unsafe { value_layout(k) },
                    Some(
                        ObjectLayout::SmallString
                            | ObjectLayout::String
                            | ObjectLayout::StringSlice
                    )
                ) {
                    active.pop();
                    w.pop_roots_to(mark);
                    return false;
                }
                rooted.push(w.push_root(v));
            }
            for rv in rooted {
                let vv = w.get_root(rv);
                if !unsafe { validate_baml_json_acyclic(w, vv, depth + 1, active) } {
                    active.pop();
                    w.pop_roots_to(mark);
                    return false;
                }
            }
            active.pop();
            w.pop_roots_to(mark);
            true
        }
        _ => false,
    }
}
