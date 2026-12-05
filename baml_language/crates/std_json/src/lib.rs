//! Native BEP-092 implementation for `baml.json`.

#![allow(non_snake_case, non_camel_case_types, clippy::unused_async_trait_impl)]

use baml_native_rt::{Any, RawVal, Root, Scope, Str};
use num_bigint::BigInt as NumBigInt;

pub mod bindings;
mod glue;

pub struct Natives;

/// Matches `baml_type::MAX_BIGINT_BITS`.
const MAX_BIGINT_BITS: u64 = 1 << 28;
/// Matches `baml_type::MAX_BIGINT_DECIMAL_DIGITS`.
#[allow(clippy::cast_possible_truncation)]
const MAX_BIGINT_DECIMAL_DIGITS: usize = (MAX_BIGINT_BITS / 3 + 2) as usize;

enum JsonNumber {
    Int(i64),
    BigInt(NumBigInt),
    Float(f64),
}

enum NumberParseError {
    Parse(String),
    AllocFailure(String),
}

fn classify_json_number(raw: &str) -> Result<JsonNumber, NumberParseError> {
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
        _ => Err(NumberParseError::Parse(format!(
            "invalid JSON: number `{raw}` overflows float"
        ))),
    }
}

fn json_node_to_root<'s>(
    cx: &mut Scope<'s>,
    node: &serde_json::Value,
) -> Result<
    Root<'s, Any>,
    crate::bindings::GcThrow<'s, Root<'s, crate::bindings::json::ParseError::Instance>>,
> {
    match node {
        serde_json::Value::Null => Ok(cx.root_value(RawVal::NULL)),
        serde_json::Value::Bool(b) => Ok(cx.root_value(RawVal::boolean(*b))),
        serde_json::Value::Number(n) => match classify_json_number(n.as_str()) {
            Ok(JsonNumber::Int(i)) => Ok(cx.root_value(RawVal::int(i))),
            Ok(JsonNumber::Float(f)) => Ok(cx.root_value(RawVal::float(f))),
            Ok(JsonNumber::BigInt(bi)) => {
                let bi_root = cx.alloc_bigint(&bi.to_signed_bytes_le());
                let raw = cx.raw_value(&bi_root);
                Ok(cx.root_value(raw))
            }
            Err(NumberParseError::Parse(message)) => Err(cx
                .root_owned(crate::bindings::json::ParseError::Owned { message })
                .into()),
            Err(NumberParseError::AllocFailure(message)) => Err(crate::bindings::GcThrow::Panic(
                crate::bindings::Panic::AllocFailure(
                    cx.root_owned(crate::bindings::panics::AllocFailure::Owned { message }),
                ),
            )),
        },
        serde_json::Value::String(s) => {
            let s_root = cx.alloc_str(s);
            let raw = cx.raw_value(&s_root);
            Ok(cx.root_value(raw))
        }
        serde_json::Value::Array(items) => {
            let mut elem_roots = Vec::with_capacity(items.len());
            for item in items {
                elem_roots.push(json_node_to_root(cx, item)?);
            }
            let raw_elems: Vec<RawVal> = elem_roots.iter().map(|r| cx.raw_value(r)).collect();
            let arr = cx.alloc_array::<Any>(&raw_elems);
            let raw = cx.raw_value(&arr);
            Ok(cx.root_value(raw))
        }
        serde_json::Value::Object(entries) => {
            let mut key_roots: Vec<Root<'s, Str>> = Vec::with_capacity(entries.len());
            let mut val_roots: Vec<Root<'s, Any>> = Vec::with_capacity(entries.len());
            for (k, v) in entries {
                key_roots.push(cx.alloc_str(k));
                val_roots.push(json_node_to_root(cx, v)?);
            }
            let raw_keys: Vec<RawVal> = key_roots.iter().map(|r| cx.raw_value(r)).collect();
            let raw_vals: Vec<RawVal> = val_roots.iter().map(|r| cx.raw_value(r)).collect();
            let map = cx.alloc_map::<Str, Any>(&raw_keys, &raw_vals);
            let raw = cx.raw_value(&map);
            Ok(cx.root_value(raw))
        }
    }
}

impl crate::bindings::json::Rust for Natives {
    fn parse<'s>(
        cx: &mut Scope<'s>,
        s: Root<'s, Str>,
    ) -> Result<
        Root<'s, Any>,
        crate::bindings::GcThrow<'s, Root<'s, crate::bindings::json::ParseError::Instance>>,
    > {
        let text = cx.str_as_str(&s).to_owned();
        let node: serde_json::Value = match serde_json::from_str(&text) {
            Ok(v) => v,
            Err(e) => {
                return Err(cx
                    .root_owned(crate::bindings::json::ParseError::Owned {
                        message: format!("invalid JSON: {e}"),
                    })
                    .into());
            }
        };
        json_node_to_root(cx, &node)
    }

    async fn _schema<'s>(
        cx: &mut crate::bindings::__rt::AsyncScope<'s>,
        _t: crate::bindings::__rt::Type<'s>,
        _aliased: bool,
    ) -> Result<
        Root<'s, Any>,
        crate::bindings::GcThrow<'s, Root<'s, crate::bindings::errors::Unsupported::Instance>>,
    > {
        Err(cx
            .root_owned(crate::bindings::errors::Unsupported::Owned {
                message: "baml.json.schema is not yet supported in the native runtime".to_string(),
            })
            .into())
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
