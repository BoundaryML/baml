use super::{ParseOptions, entry};
use crate::jsonish::{JsonishError, Value};

pub(super) fn parse<'s>(
    str: &'s str,
    options: &ParseOptions,
) -> Result<Vec<Value<'s>>, JsonishError> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum ObjState {
        Key,
        ExpectValue,
        InValue,
    }
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Frame {
        Object(ObjState),
        Array,
        Paren,
    }
    let mark_value_started = |stack: &mut [Frame]| {
        if let Some(Frame::Object(state)) = stack.last_mut()
            && *state == ObjState::ExpectValue
        {
            *state = ObjState::InValue;
        }
    };

    // Find all balanced JSON objects but w/o any fixes.
    let mut stack: Vec<Frame> = Vec::new();
    let mut json_str_start = None;
    let mut json_objects = Vec::new();
    let mut quote = None;
    let mut escaped = false;
    let mut in_line_comment = false;
    let mut in_block_comment = false;
    let mut in_unquoted = false;
    let mut after_ws = false;

    let mut chars = str.char_indices().peekable();
    while let Some((index, character)) = chars.next() {
        if in_line_comment {
            if character == '\n' {
                in_line_comment = false;
                if let Some(Frame::Object(state)) = stack.last_mut()
                    && *state == ObjState::InValue
                {
                    *state = ObjState::Key;
                }
                in_unquoted = false;
                after_ws = true;
            }
            continue;
        }
        if in_block_comment {
            if character == '*' && matches!(chars.peek(), Some(&(_, '/'))) {
                chars.next();
                in_block_comment = false;
                after_ws = true;
            }
            continue;
        }
        if let Some((delimiter, ends_object_value)) = quote {
            if escaped {
                escaped = false;
            } else if character == '\\' {
                escaped = true;
            } else if character == delimiter {
                quote = None;
                if ends_object_value
                    && let Some(Frame::Object(state)) = stack.last_mut()
                    && *state == ObjState::InValue
                {
                    *state = ObjState::Key;
                }
            }
            continue;
        }
        if !stack.is_empty() && character == '/' {
            match chars.peek() {
                Some(&(_, '/')) if !in_unquoted || after_ws => {
                    chars.next();
                    in_line_comment = true;
                    continue;
                }
                Some(&(_, '*')) => {
                    chars.next();
                    in_block_comment = true;
                    in_unquoted = false;
                    after_ws = false;
                    continue;
                }
                _ => {}
            }
        }
        if !stack.is_empty() && matches!(character, '"' | '\'' | '`') {
            let starts_value = matches!(stack.last(), Some(Frame::Object(ObjState::ExpectValue)));
            mark_value_started(&mut stack);
            quote = Some((character, starts_value));
            in_unquoted = false;
            after_ws = false;
            continue;
        }
        if character == '('
            && (in_unquoted
                || str[..index]
                    .chars()
                    .next_back()
                    .is_some_and(|c| c.is_alphanumeric() || c == '_')
                || !super::fixing_parser::is_tuple_start(str[index + 1..].chars())?)
        {
            if !stack.is_empty() {
                mark_value_started(&mut stack);
                in_unquoted = true;
            }
            after_ws = false;
            continue;
        }
        match character {
            '{' | '[' | '(' if !in_unquoted => {
                if stack.len() >= super::fixing_parser::MAX_COLLECTION_DEPTH {
                    return if json_objects.is_empty() {
                        Err(JsonishError::DepthLimitReached)
                    } else {
                        Ok(json_objects)
                    };
                }
                if stack.is_empty() {
                    json_str_start = Some(index);
                } else {
                    mark_value_started(&mut stack);
                }
                stack.push(match character {
                    '{' => Frame::Object(ObjState::Key),
                    '[' => Frame::Array,
                    '(' => Frame::Paren,
                    _ => unreachable!(),
                });
                in_unquoted = false;
                after_ws = false;
            }
            '}' | ']' | ')' if !stack.is_empty() => {
                if let Some(last) = stack.last() {
                    let matches_open = matches!(
                        (character, last),
                        ('}', Frame::Object { .. }) | (']', Frame::Array) | (')', Frame::Paren)
                    );
                    if matches_open {
                        stack.pop();
                        if let Some(Frame::Object(state)) = stack.last_mut()
                            && *state == ObjState::InValue
                        {
                            *state = ObjState::Key;
                        }
                    } else if in_unquoted {
                        after_ws = false;
                        continue;
                    } else {
                        return Err(JsonishError::MismatchedBrackets);
                    }
                }
                in_unquoted = false;
                after_ws = false;

                if stack.is_empty() {
                    let end_index = index + 1;
                    let json_str = if let Some(start) = json_str_start {
                        &str[start..end_index]
                    } else {
                        &str[..end_index]
                    };
                    match entry::parse_func(
                        json_str,
                        options.next_from_mode(super::ParsingMode::AllJsonObjects),
                        false,
                    ) {
                        Ok(json) => json_objects.push(json),
                        Err(JsonishError::DepthLimitReached) => {
                            return Err(JsonishError::DepthLimitReached);
                        }
                        Err(_e) => {
                            // Ignore errors
                        }
                    }
                }
            }
            ':' => {
                if let Some(Frame::Object(state)) = stack.last_mut()
                    && *state == ObjState::Key
                {
                    *state = ObjState::ExpectValue;
                    in_unquoted = false;
                }
                after_ws = false;
            }
            ',' => {
                if let Some(Frame::Object(state)) = stack.last_mut() {
                    *state = ObjState::Key;
                }
                in_unquoted = false;
                after_ws = false;
            }
            '\n' => {
                if let Some(Frame::Object(state)) = stack.last_mut()
                    && *state == ObjState::InValue
                {
                    *state = ObjState::Key;
                }
                in_unquoted = false;
                after_ws = true;
            }
            c if c.is_whitespace() => {
                after_ws = true;
            }
            _ => {
                if !stack.is_empty() {
                    mark_value_started(&mut stack);
                    in_unquoted = true;
                }
                after_ws = false;
            }
        }
    }

    if !stack.is_empty() {
        // We reached the end but the stack is not empty
        if let Some(start) = json_str_start {
            let json_str = &str[start..];
            match entry::parse_func(
                json_str,
                options.next_from_mode(super::ParsingMode::AllJsonObjects),
                false,
            ) {
                Ok(json) => {
                    complete_stack_head(&mut json_objects);
                    json_objects.push(json);
                }
                Err(JsonishError::DepthLimitReached) => {
                    return Err(JsonishError::DepthLimitReached);
                }
                Err(_e) => {
                    // Ignore errors
                }
            }
        }
    }

    match json_objects.len() {
        0 => Err(JsonishError::NoJsonObjectsFound),
        _ => Ok(json_objects),
    }
}

fn complete_stack_head(stack: &mut [Value<'_>]) {
    if let Some(v) = stack.last_mut() {
        v.complete_deeply();
    }
}

#[cfg(test)]
mod test {
    use std::borrow::Cow;

    use super::*;
    use crate::jsonish::CompletionState;

    #[test]
    fn test_parse() -> Result<(), JsonishError> {
        let res = parse(
            r#"```json
{
    "a": 1
}
```

Also we've got a few more!
```python
print("Hello, world!")
```

```test json
["This is a test"]
```
"#,
            &ParseOptions::default(),
        );

        let res = res?;
        assert_eq!(res.len(), 2);
        {
            let value = &res[0];
            let Value::AnyOf(value, _) = value else {
                panic!("Expected AnyOf, got {value:#?}");
            };
            assert!(
                value.contains(&Value::Object(
                    [(
                        Cow::Borrowed("a"),
                        Value::Number((1).into(), CompletionState::Complete)
                    )]
                    .into_iter()
                    .collect(),
                    CompletionState::Complete
                ))
            );
        }
        {
            let value = &res[1];
            let Value::AnyOf(value, _) = value else {
                panic!("Expected AnyOf, got {value:#?}");
            };
            assert!(value.contains(&Value::Array(
                vec![Value::String(
                    Cow::Borrowed("This is a test"),
                    CompletionState::Complete
                )],
                CompletionState::Complete
            )));
        }

        Ok(())
    }

    #[test]
    fn test_pending_object_value_preserved_across_newline() -> Result<(), JsonishError> {
        let brackets = "[".repeat(128);
        let input = format!("{{note:\nsee:{brackets}}}");
        let res = parse(&input, &ParseOptions::default())?;
        assert_eq!(res.len(), 1);
        Ok(())
    }

    #[test]
    fn test_nested_and_quoted_values_reset_parent_object_state() -> Result<(), JsonishError> {
        let nested_input = "{a:{} b:{x:1}, c:2}";
        let res = parse(nested_input, &ParseOptions::default())?;
        assert_eq!(res.len(), 1);
        let Value::AnyOf(candidates, raw) = &res[0] else {
            panic!("Expected AnyOf, got {:#?}", res[0]);
        };
        assert_eq!(raw, nested_input);
        assert!(
            candidates.iter().any(|candidate| {
                let obj = match candidate {
                    Value::FixedJson(inner, _) => inner.as_ref(),
                    other => other,
                };
                matches!(
                    obj,
                    Value::Object(fields, _) if fields.iter().any(|(k, _)| k == "c")
                )
            }),
            "expected field `c` in parsed object, got {candidates:#?}"
        );

        let quoted_input = r#"{a:"x" b:{x:1}, c:2}"#;
        let res = parse(quoted_input, &ParseOptions::default())?;
        assert_eq!(res.len(), 1);
        let Value::AnyOf(_, raw) = &res[0] else {
            panic!("Expected AnyOf, got {:#?}", res[0]);
        };
        assert_eq!(raw, quoted_input);

        let brackets = "[".repeat(128);
        let embedded_quotes = format!("{{note: say \"hello\" world:{brackets}}}");
        let res = parse(&embedded_quotes, &ParseOptions::default())?;
        assert_eq!(res.len(), 1);
        Ok(())
    }
}
