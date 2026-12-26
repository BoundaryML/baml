use std::borrow::Cow;

use super::super::dedent::dedent;
use crate::jsonish::{CompletionState, Value};

#[derive(Debug)]
pub enum JsonCollection<'s> {
    // Key, Value
    Object(Vec<Cow<'s, str>>, Vec<Value<'s>>, CompletionState),
    // Brackets and tuple parentheses share positional coercion. Retain the
    // closing delimiter while parsing so nested sequences close correctly.
    Array(Vec<Value<'s>>, CompletionState, char),
    QuotedString(Cow<'s, str>, CompletionState),
    TripleQuotedString(Cow<'s, str>, CompletionState),
    SingleQuotedString(Cow<'s, str>, CompletionState),
    // edge cases that need handling:
    // - triple backticks in a triple backtick string
    // - will the LLM terminate a triple backtick with a single backtick? probably not
    // - do we give the language specifier out? no
    // - what if the triple backtick block contains both a lang and path specifier? e.g. ```tsx path/to/file.tsx
    //   should we hand back the path?
    // - do we dedent the output?
    // - is it an acceptable heuristic to discard the first line of a triple backtick block?
    TripleBacktickString {
        lang: Option<(Cow<'s, str>, CompletionState)>,
        path: Option<(Cow<'s, str>, CompletionState)>,
        content: (Cow<'s, str>, CompletionState),
    },
    BacktickString(Cow<'s, str>, CompletionState),
    // Handles numbers, booleans, null, and unquoted strings
    UnquotedString(Cow<'s, str>, CompletionState),
    // Starting with // or #
    TrailingComment(Cow<'s, str>, CompletionState),
    // Content between /* and */
    BlockComment(Cow<'s, str>, CompletionState),
}

impl JsonCollection<'_> {
    pub fn name(&self) -> &'static str {
        match self {
            JsonCollection::Object(_, _, _) => "Object",
            JsonCollection::Array(_, _, _) => "Array",
            JsonCollection::QuotedString(_, _) => "String",
            JsonCollection::SingleQuotedString(_, _) => "String",
            JsonCollection::TripleBacktickString { .. } => "TripleBacktickString",
            JsonCollection::BacktickString(_, _) => "String",
            JsonCollection::TripleQuotedString(_, _) => "TripleQuotedString",
            JsonCollection::UnquotedString(_, _) => "UnquotedString",
            JsonCollection::TrailingComment(_, _) => "Comment",
            JsonCollection::BlockComment(_, _) => "Comment",
        }
    }

    pub fn completion_state(&self) -> CompletionState {
        match *self {
            JsonCollection::Object(_, _, s) => s,
            JsonCollection::Array(_, s, _) => s,
            JsonCollection::QuotedString(_, s) => s,
            JsonCollection::SingleQuotedString(_, s) => s,
            JsonCollection::TripleBacktickString {
                content: (_, s), ..
            } => s, // TODO: correct?
            JsonCollection::BacktickString(_, s) => s,
            JsonCollection::TripleQuotedString(_, s) => s,
            JsonCollection::UnquotedString(_, s) => s,
            JsonCollection::TrailingComment(_, s) => s,
            JsonCollection::BlockComment(_, s) => s,
        }
    }
}

impl<'s> From<JsonCollection<'s>> for Option<Value<'s>> {
    fn from(collection: JsonCollection<'s>) -> Option<Value<'s>> {
        Some(match collection {
            JsonCollection::TrailingComment(_, _) | JsonCollection::BlockComment(_, _) => {
                return None;
            }
            JsonCollection::Object(keys, values, object_completion) => {
                // log::debug!("keys: {:?}", keys);
                let mut object: Vec<_> = Vec::new();
                for (key, value) in keys.into_iter().zip(values) {
                    object.push((key, value));
                }
                Value::Object(object, object_completion)
            }
            JsonCollection::Array(values, completion_state, _) => {
                Value::Array(values, completion_state)
            }
            JsonCollection::QuotedString(s, completion_state) => Value::String(s, completion_state),
            JsonCollection::TripleQuotedString(s, completion_state) => {
                Value::String(dedent(&s).content.into(), completion_state)
            }
            JsonCollection::SingleQuotedString(s, completion_state) => {
                Value::String(s, completion_state)
            }
            JsonCollection::TripleBacktickString { content, .. } => {
                let Some((_fenced_codeblock_info, codeblock_contents)) = content.0.split_once('\n')
                else {
                    return Some(Value::String(content.0, content.1));
                };

                Value::String(dedent(codeblock_contents).content.into(), content.1)
            }
            JsonCollection::BacktickString(s, completion_state) => {
                Value::String(s, completion_state)
            }
            JsonCollection::UnquotedString(s, completion_state) => {
                let s = s.trim();
                if s == "true" {
                    Value::Boolean(true)
                } else if s == "false" {
                    Value::Boolean(false)
                } else if s == "null" {
                    Value::Null
                } else if let Ok(n) = s.parse::<i64>() {
                    Value::Number(n.into(), completion_state)
                } else if let Ok(n) = s.parse::<u64>() {
                    Value::Number(n.into(), completion_state)
                } else if is_json_integer_literal(s) {
                    const MAX_BIGINT_DECIMAL_DIGITS: usize = (1usize << 28) / 3 + 2;
                    if s.len() <= MAX_BIGINT_DECIMAL_DIGITS {
                        match s.parse::<serde_json::Number>() {
                            Ok(n) => Value::Number(n, completion_state),
                            Err(_) => Value::String(s.to_owned().into(), completion_state),
                        }
                    } else {
                        Value::String(s.to_owned().into(), completion_state)
                    }
                } else if let Ok(n) = s.parse::<f64>() {
                    match serde_json::Number::from_f64(n) {
                        Some(n) => Value::Number(n, completion_state),
                        None => Value::String(s.to_owned().into(), completion_state),
                    }
                } else {
                    Value::String(s.to_owned().into(), completion_state)
                }
            }
        })
    }
}

fn is_json_integer_literal(s: &str) -> bool {
    let digits = s.strip_prefix('-').unwrap_or(s);
    match digits.as_bytes() {
        [b'0'] => true,
        [b'1'..=b'9', rest @ ..] => rest.iter().all(u8::is_ascii_digit),
        _ => false,
    }
}
