#![allow(non_snake_case, non_camel_case_types, clippy::unused_async_trait_impl)]

// Links the definitions of the `baml_native_rt_*` hooks into the test binary.
#[cfg(all(test, not(target_family = "wasm")))]
extern crate bex2_runtime;

use baml_native_rt::{Any, Gc, Root, Str};

pub mod bindings;
#[cfg(not(test))]
mod glue;

pub struct Natives;

/// Matches `baml_type::MAX_BIGINT_DECIMAL_DIGITS`.
const MAX_BIGINT_DECIMAL_DIGITS: u64 = (1 << 28) / 3 + 2;

/// How many digits the integer has that `message` says is too large.
fn oversized_digits(message: &str) -> Option<usize> {
    let (integer, _) = message
        .strip_prefix("JSON integer `")?
        .split_once("` exceeds bigint limit")?;
    Some(integer.trim_start_matches('-').len())
}

impl crate::bindings::json::Rust for Natives {
    fn parse<'s>(
        gc: &mut Gc<'s>,
        s: Root<'s, Str>,
    ) -> Result<
        Root<'s, Any>,
        crate::bindings::GcThrow<'s, Root<'s, crate::bindings::json::ParseError::Instance>>,
    > {
        // Parsing allocates, which may move the string.
        let text = gc.str(&s).to_owned();
        let message = match gc.parse_json(&text) {
            Ok(root) => return Ok(root),
            Err(message) => message,
        };
        if let Some(digits) = oversized_digits(&message) {
            let message = format!(
                "json.parse: integer has {digits} digits, exceeding bigint limit ({MAX_BIGINT_DECIMAL_DIGITS})"
            );
            return Err(crate::bindings::GcThrow::Panic(
                crate::bindings::Panic::AllocFailure(
                    gc.alloc_owned(crate::bindings::panics::AllocFailure::Owned { message }),
                ),
            ));
        }
        Err(gc
            .alloc_owned(crate::bindings::json::ParseError::Owned { message })
            .into())
    }
}

#[cfg(test)]
mod tests {
    use super::oversized_digits;

    #[test]
    fn only_oversized_integers_count_digits() {
        let message = "JSON integer `-123` exceeds bigint limit";
        assert_eq!(oversized_digits(message), Some(3));
        assert_eq!(oversized_digits("expected value at line 1 column 1"), None);
    }
}
