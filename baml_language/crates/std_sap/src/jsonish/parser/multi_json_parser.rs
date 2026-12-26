use super::{ParseOptions, entry};
use crate::jsonish::{JsonishError, Value};

pub(super) fn parse<'s>(
    str: &'s str,
    options: &ParseOptions,
) -> Result<Vec<Value<'s>>, JsonishError> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Frame {
        Object { in_value: bool },
        Array,
        Paren,
    }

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
        if let Some(delimiter) = quote {
            if escaped {
                escaped = false;
            } else if character == '\\' {
                escaped = true;
            } else if character == delimiter {
                quote = None;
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
            quote = Some(character);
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
                }
                stack.push(match character {
                    '{' => Frame::Object { in_value: false },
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
                if let Some(Frame::Object { in_value }) = stack.last_mut() {
                    if !*in_value {
                        *in_value = true;
                        in_unquoted = false;
                    }
                }
                after_ws = false;
            }
            ',' => {
                if let Some(Frame::Object { in_value }) = stack.last_mut() {
                    *in_value = false;
                }
                in_unquoted = false;
                after_ws = false;
            }
            '\n' => {
                if let Some(Frame::Object { in_value }) = stack.last_mut() {
                    *in_value = false;
                }
                in_unquoted = false;
                after_ws = true;
            }
            c if c.is_whitespace() => {
                after_ws = true;
            }
            _ => {
                if !stack.is_empty() {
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
}
