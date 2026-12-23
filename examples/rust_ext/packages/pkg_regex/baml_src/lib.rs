use std::sync::Arc;

use baml_pkg_regex::{
    BamlStr, Throws, impls,
    root::{ParseTokenReturn, PatternError},
};

baml_pkg_regex::link!(pub struct Package);

pub struct Pattern {
    regex: regex::Regex,
}

impl impls::root::Pattern for Pattern {
    fn compile(expr: BamlStr) -> Result<Arc<Self>, Throws<PatternError>> {
        let regex = regex::Regex::new(&expr).map_err(PatternError::from_display)?;
        Ok(Arc::new(Self { regex }))
    }

    fn is_match(self: Arc<Self>, text: BamlStr) -> bool {
        self.regex.is_match(&text)
    }

    fn find_first(self: Arc<Self>, text: BamlStr) -> Option<BamlStr> {
        Some(self.regex.find(&text)?.as_str().into())
    }
}

impl impls::root::Namespace for Package {
    type Pattern = Pattern;

    fn parse_token(s: BamlStr) -> Option<ParseTokenReturn> {
        if s.is_empty() {
            return None;
        }
        Some(match s.parse() {
            Ok(number) => ParseTokenReturn::Int(number),
            Err(_) => ParseTokenReturn::String(s),
        })
    }
}
