//! Native BEP-092 implementation for `baml.json`.

#![allow(non_snake_case, non_camel_case_types, clippy::unused_async_trait_impl)]

// Links the definitions of the `baml_native_rt_*` hooks into the test binary.
#[cfg(all(test, not(target_family = "wasm")))]
extern crate bex2_runtime;

use baml_native_rt::{Any, AsyncCx, AsyncRoot, AsyncType, Gc, Root, Str};
use num_bigint::BigInt as NumBigInt;

pub mod bindings;
#[cfg(not(test))]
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
    gc: &mut Gc<'s>,
    node: &serde_json::Value,
) -> Result<Root<'s, Any>, NumberParseError> {
    match node {
        serde_json::Value::Null => Ok(gc.alloc_null()),
        serde_json::Value::Bool(b) => Ok(gc.alloc_bool(*b)),
        serde_json::Value::Number(n) => match classify_json_number(n.as_str())? {
            JsonNumber::Int(i) => Ok(gc.alloc_int(i)),
            JsonNumber::Float(f) => Ok(gc.alloc_float(f)),
            JsonNumber::BigInt(bi) => Ok(gc.alloc_bigint(&bi.to_signed_bytes_le()).into_any()),
        },
        serde_json::Value::String(s) => Ok(gc.alloc_str(s).into_any()),
        serde_json::Value::Array(items) => {
            let mut builder = gc.array_builder::<Any>(items.len());
            for item in items {
                gc.try_scoped_unit(|sub| {
                    let elem = json_node_to_root(sub, item)?;
                    builder.push(sub, elem);
                    Ok(())
                })?;
            }
            Ok(builder.finish().into_any())
        }
        serde_json::Value::Object(entries) => {
            let mut builder = gc.map_builder::<Str, Any>(entries.len());
            for (k, v) in entries {
                gc.try_scoped_unit(|sub| {
                    let k_root = sub.alloc_str(k);
                    let v_root = json_node_to_root(sub, v)?;
                    builder.insert(sub, k_root, v_root);
                    Ok(())
                })?;
            }
            Ok(builder.finish().into_any())
        }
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
        let node: serde_json::Value = match serde_json::from_str(&text) {
            Ok(v) => v,
            Err(e) => {
                return Err(gc
                    .alloc_owned(crate::bindings::json::ParseError::Owned {
                        message: format!("invalid JSON: {e}"),
                    })
                    .into());
            }
        };
        json_node_to_root(gc, &node).map_err(|err| match err {
            NumberParseError::Parse(message) => gc
                .alloc_owned(crate::bindings::json::ParseError::Owned { message })
                .into(),
            NumberParseError::AllocFailure(message) => {
                crate::bindings::GcThrow::Panic(crate::bindings::Panic::AllocFailure(
                    gc.alloc_owned(crate::bindings::panics::AllocFailure::Owned { message }),
                ))
            }
        })
    }

    async fn _schema<'s>(
        cx: &mut AsyncCx<'s>,
        _t: AsyncType<'s>,
        _aliased: bool,
    ) -> Result<
        AsyncRoot<'s, Any>,
        crate::bindings::AsyncGcThrow<
            's,
            AsyncRoot<'s, crate::bindings::errors::Unsupported::Instance>,
        >,
    > {
        Err(cx
            .with_gc(|gc| {
                gc.alloc_async(crate::bindings::errors::Unsupported::Owned {
                    message: "baml.json.schema is not yet supported in the native runtime"
                        .to_string(),
                })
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
