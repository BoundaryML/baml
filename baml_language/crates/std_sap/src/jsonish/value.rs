use std::{
    borrow::Cow,
    collections::HashSet,
    hash::{Hash, Hasher},
};

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum CompletionState {
    Incomplete,
    Complete,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fixes {
    GreppedForJSON,
    InferredArray,
}

/// A parsed value from the input. May have multiple interpretations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value<'s> {
    // Primitive Types
    String(Cow<'s, str>, CompletionState),
    Number(serde_json::Number, CompletionState),
    Boolean(bool),
    Null,

    // Complex Types
    // Note: Greg - should keys carry completion state?
    // During parsing, if we hare an incomplete key, does the parser
    // complete it and set its value to null? Or drop it?
    // If the parser drops it, we don't need to carry CompletionState.
    Object(Vec<(Cow<'s, str>, Value<'s>)>, CompletionState),
    Array(Vec<Value<'s>>, CompletionState),

    // Fixed types
    Markdown(Cow<'s, str>, Box<Value<'s>>, CompletionState),
    FixedJson(Box<Value<'s>>, Vec<Fixes>),
    AnyOf(Vec<Value<'s>>, Cow<'s, str>),
}

impl Hash for Value<'_> {
    // Hashing a Value ignores CompletionState.
    fn hash<H: Hasher>(&self, state: &mut H) {
        std::mem::discriminant(self).hash(state);

        match self {
            Value::String(s, _) => s.hash(state),
            Value::Number(n, _) => n.to_string().hash(state),
            Value::Boolean(b) => b.hash(state),
            Value::Null => "null".hash(state),
            Value::Object(o, _) => {
                for (k, v) in o {
                    k.hash(state);
                    v.hash(state);
                }
            }
            Value::Array(a, _) => {
                for v in a {
                    v.hash(state);
                }
            }
            Value::Markdown(s, v, _) => {
                s.hash(state);
                v.hash(state);
            }
            Value::FixedJson(v, _) => v.hash(state),
            Value::AnyOf(items, _) => {
                for item in items {
                    item.hash(state);
                }
            }
        }
    }
}

impl<'s> Value<'s> {
    pub(super) fn simplify(self, is_done: bool) -> Self {
        match self {
            Value::AnyOf(items, s) => {
                let as_simple_str = |s: Cow<'s, str>| {
                    Value::String(
                        s,
                        if is_done {
                            CompletionState::Complete
                        } else {
                            CompletionState::Incomplete
                        },
                    )
                };
                let mut items = items
                    .into_iter()
                    .map(|v| v.simplify(is_done))
                    .collect::<Vec<_>>();
                match items.len() {
                    0 => as_simple_str(s),
                    1 => match items.pop().expect("Expected 1 item") {
                        Value::String(content, _completion_state) if content == s => {
                            as_simple_str(s)
                        }
                        other => Value::AnyOf(vec![other], s),
                    },
                    _ => Value::AnyOf(items, s),
                }
            }
            _ => self,
        }
    }

    pub fn r#type(&self) -> String {
        match self {
            Value::String(_, _) => "String".to_string(),
            Value::Number(_, _) => "Number".to_string(),
            Value::Boolean(_) => "Boolean".to_string(),
            Value::Null => "Null".to_string(),
            Value::Object(k, _) => {
                let mut s = "Object{".to_string();
                for (key, value) in k {
                    use std::fmt::Write;
                    let _ = write!(s, "{}: {}, ", key, value.r#type());
                }
                s.push('}');
                s
            }
            Value::Array(i, _) => {
                let mut s = "Array[".to_string();
                #[allow(clippy::redundant_closure_for_method_calls)]
                let items = i
                    .iter()
                    .map(|v| v.r#type())
                    .collect::<HashSet<String>>()
                    .into_iter()
                    .collect::<Vec<String>>()
                    .join(" | ");
                s.push_str(&items);
                s.push(']');
                s
            }
            Value::Markdown(tag, item, _) => {
                format!("Markdown:{} - {}", tag, item.r#type())
            }
            Value::FixedJson(inner, fixes) => {
                format!("{} ({} fixes)", inner.r#type(), fixes.len())
            }
            Value::AnyOf(items, _) => {
                let mut s = "AnyOf[".to_string();
                for item in items {
                    s.push_str(&item.r#type());
                    s.push_str(", ");
                }
                s.push(']');
                s
            }
        }
    }

    pub fn completion_state(&self) -> &CompletionState {
        match self {
            Value::String(_, s) => s,
            Value::Number(_, s) => s,
            Value::Boolean(_) => &CompletionState::Complete,
            Value::Null => &CompletionState::Complete,
            Value::Object(_, s) => s,
            Value::Array(_, s) => s,
            Value::Markdown(_, _, s) => s,
            Value::FixedJson(v, _) => v.completion_state(),
            Value::AnyOf(choices, _) => {
                if choices
                    .iter()
                    .any(|c| c.completion_state() == &CompletionState::Incomplete)
                {
                    &CompletionState::Incomplete
                } else {
                    &CompletionState::Complete
                }
            }
        }
    }

    pub fn complete_deeply(&mut self) {
        match self {
            Value::String(_, s) => *s = CompletionState::Complete,
            Value::Number(_, s) => *s = CompletionState::Complete,
            Value::Boolean(_) => {}
            Value::Null => {}
            Value::Object(kv_pairs, s) => {
                *s = CompletionState::Complete;
                for (_, v) in kv_pairs.iter_mut() {
                    v.complete_deeply();
                }
            }
            Value::Array(elems, s) => {
                *s = CompletionState::Complete;
                for elem in elems.iter_mut() {
                    elem.complete_deeply();
                }
            }
            Value::Markdown(_, inner, s) => {
                *s = CompletionState::Complete;
                inner.complete_deeply();
            }
            Value::FixedJson(val, _fixes) => {
                val.complete_deeply();
            }
            Value::AnyOf(choices, _) => {
                for choice in choices.iter_mut() {
                    choice.complete_deeply();
                }
            }
        }
    }

    /// Converts all `Cow::Borrowed` values to `Cow::Owned` and returns the result.
    /// The result will always be `Value<'static>`.
    pub fn to_static(&self) -> Value<'static> {
        match self {
            Value::String(s, completion_state) => {
                Value::String(Cow::Owned(s.clone().into_owned()), *completion_state)
            }
            Value::Number(n, completion_state) => Value::Number(n.to_owned(), *completion_state),
            Value::Boolean(b) => Value::Boolean(*b),
            Value::Null => Value::Null,
            Value::Object(o, completion_state) => {
                let o: Vec<_> = o
                    .iter()
                    .map(|(k, v)| (Cow::Owned(k.clone().into_owned()), v.to_static()))
                    .collect();
                Value::Object(o, *completion_state)
            }
            Value::Array(a, completion_state) => {
                let a: Vec<_> = a.iter().map(Value::to_static).collect();
                Value::Array(a, *completion_state)
            }
            Value::Markdown(s, v, completion_state) => Value::Markdown(
                Cow::Owned(s.clone().into_owned()),
                Box::new(v.to_static()),
                *completion_state,
            ),
            Value::FixedJson(v, fixes) => {
                let v = v.to_static();
                Value::FixedJson(Box::new(v), fixes.clone())
            }
            Value::AnyOf(choices, s) => {
                let choices: Vec<_> = choices.iter().map(Value::to_static).collect();
                Value::AnyOf(choices, Cow::Owned(s.clone().into_owned()))
            }
        }
    }
}

impl std::fmt::Display for Value<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Value::String(s, _) => write!(f, "{s}"),
            Value::Number(n, _) => write!(f, "{n}"),
            Value::Boolean(b) => write!(f, "{b}"),
            Value::Null => write!(f, "null"),
            Value::Object(o, _) => {
                write!(f, "{{")?;
                for (i, (k, v)) in o.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{k}: {v}")?;
                }
                write!(f, "}}")
            }
            Value::Array(a, _) => {
                write!(f, "[")?;
                for (i, v) in a.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{v}")?;
                }
                write!(f, "]")
            }
            Value::Markdown(s, v, _) => write!(f, "{s}\n{v}"),
            Value::FixedJson(v, _) => write!(f, "{v}"),
            Value::AnyOf(items, s) => {
                write!(f, "AnyOf[{s},")?;
                for item in items {
                    write!(f, "{item},")?;
                }
                write!(f, "]")
            }
        }
    }
}
