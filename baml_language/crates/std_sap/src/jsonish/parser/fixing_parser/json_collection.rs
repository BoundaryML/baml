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
    // Everything that accumulates characters until it is closed.
    Text(TextKind, String, CompletionState),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextKind {
    Quoted,
    TripleQuoted,
    SingleQuoted,
    // edge cases that need handling:
    // - triple backticks in a triple backtick string
    // - will the LLM terminate a triple backtick with a single backtick? probably not
    // - do we give the language specifier out? no
    // - what if the triple backtick block contains both a lang and path specifier? e.g. ```tsx path/to/file.tsx
    //   should we hand back the path?
    // - do we dedent the output?
    // - is it an acceptable heuristic to discard the first line of a triple backtick block?
    TripleBacktick,
    Backtick,
    // Handles numbers, booleans, null, and unquoted strings
    Unquoted,
    // Starting with // or #
    TrailingComment,
    // Content between /* and */
    BlockComment,
}

impl JsonCollection<'_> {
    pub fn name(&self) -> &'static str {
        match self {
            JsonCollection::Object(..) => "Object",
            JsonCollection::Array(..) => "Array",
            JsonCollection::Text(kind, ..) => match kind {
                TextKind::Quoted | TextKind::SingleQuoted | TextKind::Backtick => "String",
                TextKind::TripleBacktick => "TripleBacktickString",
                TextKind::TripleQuoted => "TripleQuotedString",
                TextKind::Unquoted => "UnquotedString",
                TextKind::TrailingComment | TextKind::BlockComment => "Comment",
            },
        }
    }
}

impl<'s> From<JsonCollection<'s>> for Option<Value<'s>> {
    fn from(collection: JsonCollection<'s>) -> Option<Value<'s>> {
        let (kind, s, completion_state) = match collection {
            JsonCollection::Object(keys, values, completion_state) => {
                return Some(Value::Object(
                    keys.into_iter().zip(values).collect(),
                    completion_state,
                ));
            }
            JsonCollection::Array(values, completion_state, _) => {
                return Some(Value::Array(values, completion_state));
            }
            JsonCollection::Text(kind, s, completion_state) => (kind, s, completion_state),
        };
        let content = match kind {
            TextKind::TrailingComment | TextKind::BlockComment => return None,
            TextKind::Unquoted => return Some(unquoted_value(s.trim(), completion_state)),
            TextKind::Quoted | TextKind::SingleQuoted | TextKind::Backtick => s,
            TextKind::TripleQuoted => dedent(&s).content,
            TextKind::TripleBacktick => match s.split_once('\n') {
                Some((_fenced_codeblock_info, contents)) => dedent(contents).content,
                None => s,
            },
        };
        Some(Value::String(content.into(), completion_state))
    }
}

fn unquoted_value(s: &str, completion_state: CompletionState) -> Value<'static> {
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

fn is_json_integer_literal(s: &str) -> bool {
    let digits = s.strip_prefix('-').unwrap_or(s);
    match digits.as_bytes() {
        [b'0'] => true,
        [b'1'..=b'9', rest @ ..] => rest.iter().all(u8::is_ascii_digit),
        _ => false,
    }
}
