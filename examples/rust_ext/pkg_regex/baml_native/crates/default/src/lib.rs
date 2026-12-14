#![forbid(unsafe_code)]

use baml_bindings::{OwnedThrow, ParseTokenReturn, PatternError};

pub struct Functions;

pub struct Pattern {
    inner: regex::Regex,
}

impl baml_bindings::Functions for Functions {
    fn parse_token(s: &str) -> Option<ParseTokenReturn> {
        if s.is_empty() {
            None
        } else if let Ok(n) = s.parse::<i64>() {
            Some(ParseTokenReturn::Int(n))
        } else {
            Some(ParseTokenReturn::String(s.to_owned()))
        }
    }
}

impl baml_bindings::Pattern::Methods for Pattern {
    fn compile(expr: &str) -> Result<Self, OwnedThrow<PatternError::Owned>> {
        let inner = regex::Regex::new(expr).map_err(PatternError::Owned::from_display)?;
        Ok(Self { inner })
    }

    fn is_match(&self, text: &str) -> bool {
        self.inner.is_match(text)
    }

    fn find_first(&self, text: &str) -> Option<String> {
        self.inner.find(text).map(|m| m.as_str().to_owned())
    }
}
