use super::ParseOptions;
use crate::jsonish::{
    CompletionState, JsonishError, Value,
    parser::{
        fixing_parser,
        markdown_parser::{self, MarkdownResult},
        multi_json_parser,
    },
    value::Fixes,
};

pub(super) fn parse_func(
    str: &str,
    mut options: ParseOptions,
    is_done: bool,
) -> Result<Value<'_>, JsonishError> {
    options.depth += 1;
    if options.depth > 100 {
        return Err(JsonishError::DepthLimitReached);
    }

    // Parse strict RFC-8259 JSON directly so real JSON objects whose key
    // decodes to `serde_json`'s `arbitrary_precision` sentinel (including
    // Unicode escapes like `\u0024serde_json::private::Number`) remain
    // `Value::Object`, while still delegating string tokens to
    // `serde_json::from_str::<String>` (preserving `\uXXXX` / surrogate
    // decoding) and number tokens to `serde_json::Number` (preserving
    // arbitrary-precision bigints).
    if let Some(mut v) = parse_strict_json(str) {
        match &mut v {
            Value::String(_, completion_state) => {
                // The string must have been contained in quotes in order
                // to parse as a JSON string, therefore it is complete.
                *completion_state = CompletionState::Complete;
            }
            Value::Number(_, completion_state) => {
                // A bare number could have more digits coming (e.g. "42"
                // might become "420"), so mark it as Incomplete unless the
                // caller told us the input is done.
                *completion_state = if is_done {
                    CompletionState::Complete
                } else {
                    CompletionState::Incomplete
                };
            }
            Value::Boolean(_) => {}
            Value::Object(_, _) => {}
            Value::Array(_, _) => {}
            Value::Null => {}
            Value::Markdown(_, _, completion_state) => {
                *completion_state = if is_done {
                    CompletionState::Complete
                } else {
                    CompletionState::Incomplete
                };
            }
            Value::FixedJson(_, _) => {
                unreachable!("Serde deserializes into concrete values, not FixedJson")
            }
            Value::AnyOf(_, _) => {
                unreachable!("Serde deserializes into concrete values, not AnyOf")
            }
        }
        return Ok(Value::AnyOf(vec![v], str.to_string().into()));
    }

    if options.allow_markdown_json {
        match markdown_parser::parse(str, &options) {
            Ok(mut items) => match items.len() {
                0 => {}
                1 => {
                    let res = items
                        .pop()
                        .unwrap_or_else(|| unreachable!("We just checked the length"));
                    if let MarkdownResult::CodeBlock(s, v) = res {
                        let completion_state = *v.completion_state();
                        return Ok(Value::AnyOf(
                            vec![Value::Markdown(s.into(), Box::new(v), completion_state)],
                            str.to_string().into(),
                        ));
                    }
                }
                _ => {
                    // In the case of multiple JSON objects:
                    // Consider it as:
                    // [item1, item2, ..., itemN, [item1, item2, ..., itemN], str]
                    // AKA:
                    //  - All the items individually
                    //  - All the items as a list
                    //  - The original string

                    let others = items
                        .iter()
                        .filter_map(|res| match res {
                            MarkdownResult::String(s) => Some(s.as_str()),
                            MarkdownResult::CodeBlock(..) => None,
                        })
                        .filter_map(|s| {
                            parse_func(
                                s,
                                options.next_from_mode(
                                    crate::jsonish::parser::ParsingMode::JsonMarkdownString,
                                ),
                                false,
                            )
                            .ok()
                            .map(|v| v.to_static())
                        })
                        .collect::<Vec<_>>();

                    let items = items
                        .into_iter()
                        .filter_map(|res| match res {
                            MarkdownResult::CodeBlock(s, v) => Some((s, v)),
                            MarkdownResult::String(_) => None,
                        })
                        .map(|(s, v)| {
                            let cs = *v.completion_state();
                            Value::Markdown(s.into(), Box::new(v), cs)
                        })
                        .collect::<Vec<_>>();
                    let array = Value::Array(items.clone(), CompletionState::Incomplete);
                    let items = items
                        .into_iter()
                        .chain(std::iter::once(array))
                        .chain(others)
                        .collect::<Vec<_>>();
                    return Ok(Value::AnyOf(items, str.to_string().into()));
                }
            },
            Err(_e) => {}
        }
    }

    if options.all_finding_all_json_objects {
        match multi_json_parser::parse(str, &options) {
            Ok(mut items) => match items.len() {
                0 => {}
                1 => {
                    let first = items
                        .pop()
                        .unwrap_or_else(|| unreachable!("We just checked the length"));
                    match &first {
                        // if the string is the same, then we can drop this condition.
                        Value::String(content, completion_state) if content == str => {}
                        _ => {
                            let ret = Value::AnyOf(
                                vec![Value::FixedJson(
                                    Box::new(first),
                                    vec![Fixes::GreppedForJSON],
                                )],
                                str.to_string().into(),
                            );
                            return Ok(ret);
                        }
                    }
                }
                _n => {
                    let items_clone = Value::Array(items.clone(), CompletionState::Incomplete);
                    let items = items
                        .into_iter()
                        .chain(std::iter::once(items_clone))
                        .map(|v| Value::FixedJson(v.into(), vec![Fixes::GreppedForJSON]))
                        .collect::<Vec<_>>();
                    return Ok(Value::AnyOf(items, str.to_string().into()));
                }
            },
            Err(JsonishError::DepthLimitReached) => return Err(JsonishError::DepthLimitReached),
            Err(_e) => {}
        }
    }

    if options.allow_fixes {
        match fixing_parser::parse(str, &options) {
            Ok(mut items) => {
                match items.len() {
                    0 => {}
                    1 => {
                        let (v, fixes) = items
                            .pop()
                            .unwrap_or_else(|| unreachable!("We just checked the length"));
                        // drop the fix if the string is the same
                        if fixes.is_empty()
                            && matches!(&v, Value::String(content, ..) if content == str)
                        {
                        } else {
                            return Ok(Value::AnyOf(
                                vec![Value::FixedJson(v.into(), fixes)],
                                str.to_string().into(),
                            ));
                        }
                    }
                    _ => {
                        // In the case of multiple JSON objects:
                        // Consider it as:
                        // [item1, item2, ..., itemN, [item1, item2, ..., itemN], str]
                        // AKA:
                        //  - All the items individually
                        //  - All the items as a list
                        //  - The original string

                        let items = items
                            .into_iter()
                            .map(|(v, fixes)| Value::FixedJson(v.into(), fixes))
                            .collect::<Vec<_>>();

                        let items_clone = Value::Array(items.clone(), CompletionState::Incomplete);

                        let items = items
                            .into_iter()
                            .chain(std::iter::once(items_clone))
                            .collect::<Vec<_>>();
                        return Ok(Value::AnyOf(items, str.to_string().into()));
                    }
                }
            }
            Err(JsonishError::DepthLimitReached) => return Err(JsonishError::DepthLimitReached),
            Err(_e) => {}
        }
    }

    if options.allow_as_string {
        return Ok(Value::String(
            str.to_string().into(),
            if is_done {
                CompletionState::Complete
            } else {
                CompletionState::Incomplete
            },
        ));
    }

    Err(JsonishError::ParseFailed)
}

pub fn parse(str: &str, options: ParseOptions, is_done: bool) -> Result<Value<'_>, JsonishError> {
    let res = parse_func(str, options, is_done)?;
    let mut res = res.simplify(is_done);
    if is_done {
        // Nothing more is coming: every node, including one the fixing parser
        // left open (`[1, 2, 3`), is as complete as it will ever be.
        res.complete_deeply();
    }
    Ok(res)
}

/// Strict RFC-8259 JSON parser used for the fast strict-JSON path.
/// Delegates string decoding to `serde_json::from_str::<String>` and number
/// storage to `serde_json::Number` so Unicode escapes and arbitrary-precision
/// integers match `serde_json` exactly without misclassifying real objects
/// whose key decodes to `$serde_json::private::Number`.
fn parse_strict_json(input: &str) -> Option<Value<'static>> {
    struct Parser<'a> {
        src: &'a str,
        bytes: &'a [u8],
        pos: usize,
        depth: usize,
    }

    impl Parser<'_> {
        const MAX_DEPTH: usize = 128;
        const MAX_BIGINT_DECIMAL_DIGITS: usize = (1usize << 28) / 3 + 2;

        fn skip_ws(&mut self) {
            while let Some(&b) = self.bytes.get(self.pos) {
                if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
                    self.pos += 1;
                } else {
                    break;
                }
            }
        }

        fn parse_value(&mut self) -> Option<Value<'static>> {
            self.skip_ws();
            let &b = self.bytes.get(self.pos)?;
            match b {
                b'{' => self.parse_object(),
                b'[' => self.parse_array(),
                b'"' => self
                    .parse_string()
                    .map(|s| Value::String(s.into(), CompletionState::Complete)),
                b't' => {
                    if self.src[self.pos..].starts_with("true") {
                        self.pos += 4;
                        Some(Value::Boolean(true))
                    } else {
                        None
                    }
                }
                b'f' => {
                    if self.src[self.pos..].starts_with("false") {
                        self.pos += 5;
                        Some(Value::Boolean(false))
                    } else {
                        None
                    }
                }
                b'n' => {
                    if self.src[self.pos..].starts_with("null") {
                        self.pos += 4;
                        Some(Value::Null)
                    } else {
                        None
                    }
                }
                b'-' | b'0'..=b'9' => self.parse_number(),
                _ => None,
            }
        }

        fn parse_string(&mut self) -> Option<String> {
            let start = self.pos;
            if *self.bytes.get(self.pos)? != b'"' {
                return None;
            }
            self.pos += 1;
            let mut escaped = false;
            while let Some(&b) = self.bytes.get(self.pos) {
                self.pos += 1;
                if escaped {
                    escaped = false;
                } else if b == b'\\' {
                    escaped = true;
                } else if b == b'"' {
                    return serde_json::from_str::<String>(&self.src[start..self.pos]).ok();
                }
            }
            None
        }

        fn parse_number(&mut self) -> Option<Value<'static>> {
            let start = self.pos;
            if self.bytes.get(self.pos) == Some(&b'-') {
                self.pos += 1;
            }
            match *self.bytes.get(self.pos)? {
                b'0' => self.pos += 1,
                b'1'..=b'9' => {
                    self.pos += 1;
                    while matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
                        self.pos += 1;
                    }
                }
                _ => return None,
            }
            if self.bytes.get(self.pos) == Some(&b'.') {
                self.pos += 1;
                if !matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
                    return None;
                }
                while matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            if matches!(self.bytes.get(self.pos), Some(b'e' | b'E')) {
                self.pos += 1;
                if matches!(self.bytes.get(self.pos), Some(b'+' | b'-')) {
                    self.pos += 1;
                }
                if !matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
                    return None;
                }
                while matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            let raw = &self.src[start..self.pos];
            if raw.len() > Self::MAX_BIGINT_DECIMAL_DIGITS {
                return None;
            }
            let num = raw.parse::<serde_json::Number>().ok()?;
            Some(Value::Number(num, CompletionState::Complete))
        }

        fn parse_array(&mut self) -> Option<Value<'static>> {
            self.depth += 1;
            if self.depth > Self::MAX_DEPTH {
                return None;
            }
            self.pos += 1; // '['
            self.skip_ws();
            let mut items = Vec::new();
            if self.bytes.get(self.pos) == Some(&b']') {
                self.pos += 1;
                self.depth -= 1;
                return Some(Value::Array(items, CompletionState::Complete));
            }
            loop {
                items.push(self.parse_value()?);
                self.skip_ws();
                match *self.bytes.get(self.pos)? {
                    b',' => self.pos += 1,
                    b']' => {
                        self.pos += 1;
                        self.depth -= 1;
                        return Some(Value::Array(items, CompletionState::Complete));
                    }
                    _ => return None,
                }
            }
        }

        fn parse_object(&mut self) -> Option<Value<'static>> {
            self.depth += 1;
            if self.depth > Self::MAX_DEPTH {
                return None;
            }
            self.pos += 1; // '{'
            self.skip_ws();
            let mut entries = Vec::new();
            if self.bytes.get(self.pos) == Some(&b'}') {
                self.pos += 1;
                self.depth -= 1;
                return Some(Value::Object(entries, CompletionState::Complete));
            }
            loop {
                self.skip_ws();
                let key = self.parse_string()?;
                self.skip_ws();
                if self.bytes.get(self.pos) != Some(&b':') {
                    return None;
                }
                self.pos += 1;
                let value = self.parse_value()?;
                entries.push((key.into(), value));
                self.skip_ws();
                match *self.bytes.get(self.pos)? {
                    b',' => self.pos += 1,
                    b'}' => {
                        self.pos += 1;
                        self.depth -= 1;
                        return Some(Value::Object(entries, CompletionState::Complete));
                    }
                    _ => return None,
                }
            }
        }
    }

    let mut parser = Parser {
        src: input,
        bytes: input.as_bytes(),
        pos: 0,
        depth: 0,
    };
    let value = parser.parse_value()?;
    parser.skip_ws();
    if parser.pos == parser.bytes.len() {
        Some(value)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jsonish::{CompletionState, Value};

    fn to_any_of<'s>(inner: Value<'s>, s: &str) -> Value<'s> {
        Value::AnyOf(vec![inner], s.to_string().into())
    }

    fn to_fixed<'s>(inner: Value<'s>, fixes: &[Fixes]) -> Value<'s> {
        Value::FixedJson(Box::new(inner), fixes.to_vec())
    }

    #[test]
    fn test_partial_int() {
        let res = parse_func("1", ParseOptions::default(), false).unwrap();
        assert_eq!(
            res,
            to_any_of(Value::Number(1.into(), CompletionState::Incomplete), "1")
        );
    }

    #[test]
    fn test_complete_list() {
        let res = parse_func("[1]", ParseOptions::default(), false).unwrap();
        assert_eq!(
            res,
            to_any_of(
                Value::Array(
                    vec![Value::Number(1.into(), CompletionState::Complete)],
                    CompletionState::Complete
                ),
                "[1]"
            )
        );
    }

    #[test]
    fn test_incomplete_list() {
        let res = parse_func("[1, 2", ParseOptions::default(), false).unwrap();
        assert_eq!(
            res,
            to_any_of(
                to_fixed(
                    to_any_of(
                        to_fixed(
                            Value::Array(
                                vec![
                                    Value::Number(1.into(), CompletionState::Complete),
                                    Value::Number(2.into(), CompletionState::Incomplete),
                                ],
                                CompletionState::Incomplete
                            ),
                            &[]
                        ),
                        "[1, 2"
                    ),
                    &[Fixes::GreppedForJSON]
                ),
                "[1, 2"
            )
        );
    }

    #[test]
    fn test_incomplete_nested_list() {
        let res = parse_func("[1, 2, [3", ParseOptions::default(), false).unwrap();
        assert_eq!(
            res,
            to_any_of(
                to_fixed(
                    to_any_of(
                        to_fixed(
                            Value::Array(
                                vec![
                                    Value::Number(1.into(), CompletionState::Complete),
                                    Value::Number(2.into(), CompletionState::Complete),
                                    Value::Array(
                                        vec![Value::Number(3.into(), CompletionState::Incomplete),],
                                        CompletionState::Incomplete
                                    )
                                ],
                                CompletionState::Incomplete
                            ),
                            &[]
                        ),
                        "[1, 2, [3"
                    ),
                    &[Fixes::GreppedForJSON]
                ),
                "[1, 2, [3"
            )
        );
    }

    #[test]
    fn test_markdown_multi_item_does_not_reparse_entire_input_as_string() {
        // When markdown parsing yields multiple items (e.g., multiple code blocks plus trailing text),
        // we should only parse the trailing text in JsonMarkdownString mode, not the full original input.
        //
        // Re-parsing the full input can create nested AnyOf structures that later leak via Display
        // (e.g. strings like `AnyOf[{,AnyOf[{,{},],]]i`).
        fn contains_trimmed_string(value: &Value, needle: &str) -> bool {
            match value {
                Value::String(s, _) => s.trim() == needle,
                Value::Object(kvs, _) => {
                    kvs.iter().any(|(_, v)| contains_trimmed_string(v, needle))
                }
                Value::Array(items, _) => items.iter().any(|v| contains_trimmed_string(v, needle)),
                Value::Markdown(_, v, _) => contains_trimmed_string(v, needle),
                Value::FixedJson(v, _) => contains_trimmed_string(v, needle),
                Value::AnyOf(choices, original) => {
                    original.trim() == needle
                        || choices.iter().any(|v| contains_trimmed_string(v, needle))
                }
                Value::Number(_, _) | Value::Boolean(_) | Value::Null => false,
            }
        }

        let input = r#"```json
{"a": 1}
```

```json
{"b": 2}
```

i"#;

        let res = parse_func(input, ParseOptions::default(), false).unwrap();
        let Value::AnyOf(choices, _) = res else {
            panic!("Expected AnyOf, got {res:#?}");
        };

        let contains_trailing_i = choices.iter().any(|v| contains_trimmed_string(v, "i"));
        assert!(
            contains_trailing_i,
            "Expected trailing markdown string candidate, got {choices:#?}"
        );

        assert!(
            !choices
                .iter()
                .any(|v| matches!(v, Value::AnyOf(_, original) if original == input)),
            "Unexpected re-parse of the full input in markdown string candidates: {choices:#?}"
        );
    }

    #[test]
    fn preserves_literal_serde_json_private_number_object() {
        let input = r#"{"$serde_json::private::Number":"42"}"#;
        let res = parse_func(input, ParseOptions::default(), true).unwrap();
        let Value::AnyOf(choices, _) = res else {
            panic!("Expected AnyOf, got {res:#?}");
        };
        let has_object = choices.iter().any(|v| {
            matches!(
                v,
                Value::Object(entries, _)
                    if entries.len() == 1
                        && entries[0].0.as_ref() == "$serde_json::private::Number"
                        && matches!(&entries[0].1, Value::String(s, _) if s.as_ref() == "42")
            )
        });
        assert!(
            has_object,
            "expected literal object to be preserved as Value::Object, got {choices:#?}"
        );

        let precision_input = r#"{"note":"$serde_json::private::Number","n":18446744073709551617}"#;
        let res = parse_func(precision_input, ParseOptions::default(), true).unwrap();
        let Value::AnyOf(choices, _) = res else {
            panic!("Expected AnyOf, got {res:#?}");
        };
        let has_exact_bigint = choices.iter().any(|v| {
            matches!(
                v,
                Value::Object(entries, _)
                    if entries.len() == 2
                        && matches!(&entries[1].1, Value::Number(n, _) if n.to_string() == "18446744073709551617")
            )
        });
        assert!(
            has_exact_bigint,
            "expected arbitrary-precision integer to survive sentinel path, got {choices:#?}"
        );

        let unicode_input = r#"["$serde_json::private::Number","\u0041"]"#;
        let res = parse_func(unicode_input, ParseOptions::default(), true).unwrap();
        let Value::AnyOf(choices, _) = res else {
            panic!("Expected AnyOf, got {res:#?}");
        };
        let has_decoded_unicode = choices.iter().any(|v| {
            matches!(
                v,
                Value::Array(items, _)
                    if items.len() == 2
                        && matches!(&items[1], Value::String(s, _) if s.as_ref() == "A")
            )
        });
        assert!(
            has_decoded_unicode,
            "expected Unicode escape to decode cleanly on sentinel path, got {choices:#?}"
        );

        let escaped_sentinel = r#"{"\u0024serde_json::private::Number":"123"}"#;
        let res = parse_func(escaped_sentinel, ParseOptions::default(), true).unwrap();
        let Value::AnyOf(choices, _) = res else {
            panic!("Expected AnyOf, got {res:#?}");
        };
        let has_escaped_object = choices.iter().any(|v| {
            matches!(
                v,
                Value::Object(entries, _)
                    if entries.len() == 1
                        && entries[0].0.as_ref() == "$serde_json::private::Number"
                        && matches!(&entries[0].1, Value::String(s, _) if s.as_ref() == "123")
            )
        });
        assert!(
            has_escaped_object,
            "expected Unicode-escaped sentinel key to remain Value::Object, got {choices:#?}"
        );
    }

    #[test]
    fn repair_parser_preserves_bigint_and_bounds_nesting() {
        fn has_exact_number(v: &Value<'_>, expected: &str) -> bool {
            match v {
                Value::Number(n, _) => n.to_string() == expected,
                Value::Object(entries, _) => entries
                    .iter()
                    .any(|(_, val)| has_exact_number(val, expected)),
                Value::Array(items, _) => items.iter().any(|val| has_exact_number(val, expected)),
                Value::Markdown(_, inner, _) | Value::FixedJson(inner, _) => {
                    has_exact_number(inner, expected)
                }
                Value::AnyOf(choices, _) => choices.iter().any(|c| has_exact_number(c, expected)),
                Value::String(_, _) | Value::Boolean(_) | Value::Null => false,
            }
        }

        let unclosed = r#"{"n":18446744073709551617"#;
        let res = parse(unclosed, ParseOptions::default(), true).unwrap();
        assert!(
            has_exact_number(&res, "18446744073709551617"),
            "expected unclosed object repair to preserve exact bigint digits, got {res:#?}"
        );

        let deeply_nested = "[".repeat(512);
        let err = parse(&deeply_nested, ParseOptions::default(), true)
            .expect_err("deeply nested unclosed arrays must hit depth limit");
        assert!(
            matches!(err, JsonishError::DepthLimitReached),
            "expected DepthLimitReached, got {err:?}"
        );

        let deeply_nested_parens = "(".repeat(512);
        let err = parse(&deeply_nested_parens, ParseOptions::default(), true)
            .expect_err("deeply nested parens must hit depth limit without quadratic scan");
        assert!(
            matches!(err, JsonishError::DepthLimitReached),
            "expected DepthLimitReached for parens, got {err:?}"
        );
    }

    #[test]
    fn repair_parser_handles_escaped_quotes_and_unicode_escapes() {
        fn unwrap_fixed<'a>(v: &'a Value<'a>) -> &'a Value<'a> {
            match v {
                Value::FixedJson(inner, _) => unwrap_fixed(inner),
                other => other,
            }
        }

        fn has_string_array(v: &Value<'_>, expected: &[&str]) -> bool {
            match v {
                Value::Array(items, _)
                    if items.len() == expected.len()
                        && items.iter().zip(expected).all(|(item, exp)| {
                            matches!(unwrap_fixed(item), Value::String(s, _) if s.as_ref() == *exp)
                        }) =>
                {
                    true
                }
                Value::Markdown(_, inner, _) | Value::FixedJson(inner, _) => {
                    has_string_array(inner, expected)
                }
                Value::AnyOf(choices, _) => choices.iter().any(|c| has_string_array(c, expected)),
                _ => false,
            }
        }

        fn has_object_field_string(v: &Value<'_>, key: &str, expected: &str) -> bool {
            match v {
                Value::Object(entries, _) => entries.iter().any(|(k, val)| {
                    k.as_ref() == key
                        && matches!(val, Value::String(s, _) if s.as_ref() == expected)
                }),
                Value::Markdown(_, inner, _) | Value::FixedJson(inner, _) => {
                    has_object_field_string(inner, key, expected)
                }
                Value::AnyOf(choices, _) => choices
                    .iter()
                    .any(|c| has_object_field_string(c, key, expected)),
                _ => false,
            }
        }

        fn has_object_field_number(v: &Value<'_>, key: &str, expected: &str) -> bool {
            match v {
                Value::Object(entries, _) => entries.iter().any(|(k, val)| {
                    k.as_ref() == key
                        && matches!(val, Value::Number(n, _) if n.to_string() == expected)
                }),
                Value::Array(items, _) => items
                    .iter()
                    .any(|item| has_object_field_number(item, key, expected)),
                Value::Markdown(_, inner, _) | Value::FixedJson(inner, _) => {
                    has_object_field_number(inner, key, expected)
                }
                Value::AnyOf(choices, _) => choices
                    .iter()
                    .any(|c| has_object_field_number(c, key, expected)),
                _ => false,
            }
        }

        let trailing_comma_escaped = r#"["a\"b","c",]"#;
        let res = parse(trailing_comma_escaped, ParseOptions::default(), true).unwrap();
        assert!(
            has_string_array(&res, &[r#"a"b"#, "c"]),
            "expected escaped quote not to swallow second array element, got {res:#?}"
        );

        let unclosed_unicode = r#"{"name":"\u0041""#;
        let res = parse(unclosed_unicode, ParseOptions::default(), true).unwrap();
        assert!(
            has_object_field_string(&res, "name", "A"),
            "expected unclosed object unicode escape to decode to 'A', got {res:#?}"
        );

        let unclosed_surrogate = r#"{"emoji":"\uD83D\uDE00""#;
        let res = parse(unclosed_surrogate, ParseOptions::default(), true).unwrap();
        assert!(
            has_object_field_string(&res, "emoji", "😀"),
            "expected unclosed object surrogate pair to decode to emoji, got {res:#?}"
        );

        let truncated_escape = r#"{"cut":"\u00"#;
        let res = parse(truncated_escape, ParseOptions::default(), true).unwrap();
        assert!(
            has_object_field_string(&res, "cut", r"\u00"),
            "expected truncated escape to be preserved literally, got {res:#?}"
        );

        let bad_escape = r#"{"bad":"\u00ZZ""#;
        let res = parse(bad_escape, ParseOptions::default(), true).unwrap();
        assert!(
            has_object_field_string(&res, "bad", r"\u00ZZ"),
            "expected invalid escape to preserve trailing chars, got {res:#?}"
        );

        let escaped_slash = r#"{"url":"https:\/\/example.com""#;
        let res = parse(escaped_slash, ParseOptions::default(), true).unwrap();
        assert!(
            has_object_field_string(&res, "url", "https://example.com"),
            "expected escaped forward slashes to decode in repair path, got {res:#?}"
        );

        let max_depth_with_scalar = format!("{}1,{}", "[".repeat(128), "]".repeat(128));
        let res = parse(&max_depth_with_scalar, ParseOptions::default(), true).unwrap();
        assert!(
            !matches!(res, Value::String(_, _)),
            "expected 128 nested arrays with scalar + trailing comma to parse, got {res:#?}"
        );

        let commented_brackets = format!("[//{}\n1]", "[".repeat(128));
        let res = parse(&commented_brackets, ParseOptions::default(), true).unwrap();
        assert!(
            !matches!(res, Value::String(_, _)),
            "expected brackets inside line comment not to trigger depth limit, got {res:#?}"
        );

        let adjacent_strings = r#""a"'b'"#;
        let res = parse(adjacent_strings, ParseOptions::default(), true).unwrap();
        assert!(
            has_string_array(&res, &["a", "b"]),
            "expected adjacent quoted strings to infer string array, got {res:#?}"
        );

        let url_then_object = r#"{url:http://x} "result: {"n":1}"#;
        let res = parse(url_then_object, ParseOptions::default(), true).unwrap();
        assert!(
            has_object_field_number(&res, "n", "1"),
            "expected unquoted URL `//` not to swallow later object candidate, got {res:#?}"
        );

        let url_brackets = format!("{{url:http://x/{}}}", "[".repeat(128));
        let expected_url = format!("http://x/{}", "[".repeat(128));
        for is_done in [true, false] {
            let res = parse(&url_brackets, ParseOptions::default(), is_done).unwrap();
            assert!(
                has_object_field_string(&res, "url", &expected_url),
                "expected unquoted URL brackets not to trip depth limit (is_done={is_done}), got {res:#?}"
            );
        }
        let streaming_url_brackets = format!("{{url:http://x/{}", "[".repeat(128));
        let res = parse(&streaming_url_brackets, ParseOptions::default(), false).unwrap();
        assert!(
            has_object_field_string(&res, "url", &expected_url),
            "expected streaming unquoted URL brackets not to trip depth limit, got {res:#?}"
        );

        let balanced_url_brackets = r#"{url:http://x/[a]} "result: {"n":1}"#;
        let res = parse(balanced_url_brackets, ParseOptions::default(), true).unwrap();
        assert!(
            has_object_field_number(&res, "n", "1"),
            "expected balanced brackets inside unquoted URL not to abort candidate scan, got {res:#?}"
        );

        let spaced_brackets = format!("{{note: see {}}}", "[".repeat(128));
        let expected_note = format!("see {}", "[".repeat(128));
        let res = parse(&spaced_brackets, ParseOptions::default(), true).unwrap();
        assert!(
            has_object_field_string(&res, "note", &expected_note),
            "expected brackets after space in unquoted value not to trip depth limit, got {res:#?}"
        );

        let spaced_mismatched = r#"{note: see [a or (b, n: 1} {"m": 2}"#;
        let res = parse(spaced_mismatched, ParseOptions::default(), true).unwrap();
        assert!(
            has_object_field_number(&res, "m", "2"),
            "expected brackets/parens in unquoted value not to hide later object, got {res:#?}"
        );
    }
}
