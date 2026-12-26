mod json_collection;
mod json_parse_state;

use self::json_parse_state::JsonParseState;
use super::ParseOptions;
use crate::jsonish::{CompletionState, JsonishError, Value, value::Fixes};

/// Maximum nested collection/paren depth accepted by the repair and multi-JSON
/// parsers before returning [`JsonishError::DepthLimitReached`].
pub(super) const MAX_COLLECTION_DEPTH: usize = 128;

/// Distinguish positional data from grouping and function signatures in prose.
/// Complete nonempty tuples need a comma; incomplete data can still stream.
pub(super) fn is_tuple_start(mut chars: impl Iterator<Item = char>) -> Result<bool, JsonishError> {
    let mut stack = Vec::new();
    let mut quote = None;
    let mut escaped = false;
    let mut comma = false;
    let mut first = None;
    while let Some(c) = chars.next() {
        if let Some(delimiter) = quote {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == delimiter {
                quote = None;
            }
            continue;
        }
        if c == ')' && stack.is_empty() {
            return Ok((comma || first.is_none())
                && !matches!(chars.find(|c| !c.is_whitespace()), Some('=' | '-')));
        }
        if !c.is_whitespace() && first.is_none() {
            first = Some(c);
        }
        match c {
            '"' | '\'' | '`' => quote = Some(c),
            '(' => {
                if stack.len() >= MAX_COLLECTION_DEPTH {
                    return Err(JsonishError::DepthLimitReached);
                }
                stack.push(')');
            }
            '[' => {
                if stack.len() >= MAX_COLLECTION_DEPTH {
                    return Err(JsonishError::DepthLimitReached);
                }
                stack.push(']');
            }
            '{' => {
                if stack.len() >= MAX_COLLECTION_DEPTH {
                    return Err(JsonishError::DepthLimitReached);
                }
                stack.push('}');
            }
            ')' | ']' | '}' => {
                if stack.pop() != Some(c) {
                    return Ok(false);
                }
            }
            ',' if stack.is_empty() => comma = true,
            ':' if stack.is_empty() => return Ok(false),
            _ => {}
        }
    }
    Ok(comma
        || first.is_none_or(|c| {
            c.is_ascii_digit()
                || matches!(
                    c,
                    '"' | '\'' | '`' | '-' | '[' | '{' | '(' | 't' | 'f' | 'n'
                )
        }))
}

pub(super) fn parse<'s>(
    str: &'s str,
    _options: &ParseOptions,
) -> Result<Vec<(Value<'s>, Vec<Fixes>)>, JsonishError> {
    // Try to fix some common JSON issues
    // - Unquoted single word strings
    // - Single quoted strings
    // - Double quoted strings with badly escaped characters
    // - Numbers
    // - Numbers starting with a .
    // - Booleans
    // - Null
    // - Arrays
    // - Objects
    // - Comments
    // - Trailing commas
    // - Leading commas
    // - Unterminated comments
    // - Unterminated arrays
    // - Unterminated objects
    // - Unterminated strings

    let mut state = JsonParseState::new();

    let mut chars = str.char_indices();
    while let Some((count, c)) = chars.next() {
        // NB: this iterator must yield CHARACTER ordinals, not byte offsets.
        // `process_token` returns how many entries to skip, and we advance
        // `chars` (a char iterator) by that many `next()` calls below. Using
        // `char_indices()` here would return byte offsets, which over-advance
        // for multi-byte UTF-8 and corrupt the following token (e.g. eat the
        // front of the next object key).
        let peekable = str[count + c.len_utf8()..].chars().enumerate().peekable();
        match state.process_token(c, peekable) {
            Ok(increments) => {
                for _ in 0..increments {
                    chars.next();
                }
            }
            Err(e) => {
                return Err(e);
            }
        }
    }

    // If we still have a collection open, close it
    while !state.collection_stack.is_empty() {
        state.complete_collection(CompletionState::Incomplete);
    }

    // Determine what to return.

    match state.completed_values.len() {
        0 => Err(JsonishError::NoJsonObjectsFound),
        1 => state
            .completed_values
            .pop()
            .map(|(_name, value, fixes)| Ok(vec![(value, fixes)]))
            .unwrap_or_else(|| unreachable!("We just checked the length")),
        _ => {
            if state.completed_values.iter().all(|f| f.0 == "string") {
                // If all the values are strings, return them as an array of strings
                Ok(vec![(
                    Value::Array(
                        state
                            .completed_values
                            .into_iter()
                            .map(|f| Value::FixedJson(f.1.into(), f.2))
                            .collect(),
                        CompletionState::Incomplete, // TODO: Is it complete?
                    ),
                    vec![Fixes::InferredArray],
                )])
            } else {
                // Filter for only objects and arrays
                let values: Vec<(Value<'s>, Vec<Fixes>)> = state
                    .completed_values
                    .into_iter()
                    .filter_map(|f| {
                        if f.0 == "Object" || f.0 == "Array" {
                            Some((f.1, f.2))
                        } else {
                            None
                        }
                    })
                    .collect();
                match values.len() {
                    0 => Err(JsonishError::NoJsonObjectsFound),
                    _ => Ok(values),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jsonish::{ParseOptions, Value};

    #[test]
    fn tuple_openers_distinguish_data_from_function_text() {
        for tail in ["1, true)", "\"a\",)", ")", "1", "1,", "(1,), true)"] {
            assert!(is_tuple_start(tail.chars()).unwrap(), "({tail}");
        }
        for tail in [
            "1)",
            "\"hello\")",
            ") => void",
            "filters: object) => void",
            "a, b) -> int",
        ] {
            assert!(!is_tuple_start(tail.chars()).unwrap(), "({tail}");
        }
        let deep = "(".repeat(MAX_COLLECTION_DEPTH + 10);
        assert!(matches!(
            is_tuple_start(deep.chars()),
            Err(JsonishError::DepthLimitReached)
        ));
    }

    #[test]
    fn test_partial_array() {
        let opts = ParseOptions::default();
        let vals = parse("[12", &opts).unwrap();

        match vals[0].0.clone() {
            Value::Array(xs, array_cmplt) => {
                assert_eq!(xs.len(), 1);
                assert_eq!(array_cmplt, CompletionState::Incomplete);
                match &xs[0] {
                    Value::Number(n, n_cmplt) => {
                        assert_eq!(n, &serde_json::Number::from(12));
                        assert_eq!(n_cmplt, &CompletionState::Incomplete);
                    }
                    _ => panic!("Expected number"),
                }
            }
            _ => panic!("Expected array"),
        }
    }

    #[test]
    fn test_partial_object() {
        let opts = ParseOptions::default();
        let vals = parse(r#"{"a": 11, "b": 22"#, &opts).unwrap();
        match &vals[0].0 {
            Value::Object(fields, obj_cmplt) => {
                assert_eq!(fields.len(), 2);
                assert_eq!(obj_cmplt, &CompletionState::Incomplete);
                match (&fields[0], &fields[1]) {
                    ((key_a, Value::Number(a, a_cmplt)), (key_b, Value::Number(b, b_cmplt))) => {
                        assert_eq!(key_a, "a");
                        assert_eq!(key_b, "b");
                        assert_eq!(a, &serde_json::Number::from(11));
                        assert_eq!(b, &serde_json::Number::from(22));
                        assert_eq!(a_cmplt, &CompletionState::Complete);
                        assert_eq!(b_cmplt, &CompletionState::Incomplete);
                    }
                    _ => panic!("Expected two numbers."),
                }
            }
            _ => panic!("Expected object"),
        }
    }

    #[test]
    fn test_partial_object_newlines() {
        let opts = ParseOptions::default();
        let vals = parse("{\n \"a\": 11, \n \"b\": 22", &opts).unwrap();
        match &vals[0].0 {
            Value::Object(fields, obj_cmplt) => {
                assert_eq!(fields.len(), 2);
                assert_eq!(obj_cmplt, &CompletionState::Incomplete);
                match (&fields[0], &fields[1]) {
                    ((key_a, Value::Number(a, a_cmplt)), (key_b, Value::Number(b, b_cmplt))) => {
                        assert_eq!(key_a, "a");
                        assert_eq!(key_b, "b");
                        assert_eq!(a, &serde_json::Number::from(11));
                        assert_eq!(b, &serde_json::Number::from(22));
                        assert_eq!(a_cmplt, &CompletionState::Complete);
                        assert_eq!(b_cmplt, &CompletionState::Incomplete);
                    }
                    _ => panic!("Expected two numbers."),
                }
            }
            _ => panic!("Expected object"),
        }
    }
    // Regression tests for the off-by-one fix in should_close_unescaped_string.
    // When the iterator exhausts without finding a structural delimiter, the
    // counter must account for the last consumed character to prevent the outer
    // loop from re-processing it. These tests fail without the fix.
    //
    // Note: The InObjectValue branch has the same bug but it only manifests
    // during streaming (multiple parse() calls on successive chunks), not in
    // single-pass parsing, so it cannot be tested at this level.Expand commentComment on lines R174 to R181Resolved

    #[test]
    fn test_partial_unquoted_key_no_char_duplication() {
        // InObjectKey: unquoted key "mykey", stream ends before ':' is found.
        // Without the fix, the off-by-one causes the last char to be
        // re-processed, creating a spurious key-value pair.
        let opts = ParseOptions::default();
        let vals = parse(r#"{mykey"#, &opts).unwrap();
        match &vals[0].0 {
            Value::Object(fields, _) => {
                assert_eq!(fields.len(), 0, "No complete key-value pair yet");
            }
            _ => panic!("Expected object"),
        }
    }

    #[test]
    fn test_partial_unquoted_toplevel_no_char_duplication() {
        // InNothing: unquoted string at top level, stream ends without '{' or '['.
        // Without the fix, the off-by-one corrupts parsing so no value is produced.
        let opts = ParseOptions::default();
        let vals = parse("foobar", &opts).unwrap();
        match &vals[0].0 {
            Value::String(s, cmplt) => {
                assert_eq!(
                    s, "foobar",
                    "Top-level string should be 'foobar' without duplicated chars"
                );
                assert_eq!(cmplt, &CompletionState::Incomplete);
            }
            _ => panic!("Expected string, got: {:?}", vals[0].0),
        }
    }
}
