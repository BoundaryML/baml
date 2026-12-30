//! Identifier hygiene: BAML names → Rust identifiers.
//!
//! BAML identifiers can collide with Rust keywords. Most keywords are
//! representable as raw identifiers (`r#type`); the handful that are not
//! (`crate`, `self`, `Self`, `super`, plus the non-identifier `_`) get a
//! trailing underscore. The *on-disk* module path segment never carries
//! the `r#` prefix — `mod r#type;` resolves to the directory `type/`.

use proc_macro2::{Ident, Span};

pub(crate) fn ident(name: &str) -> Ident {
    assert!(
        name.chars()
            .next()
            .is_some_and(|c| c.is_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_alphanumeric() || c == '_'),
        "generator bug: `{name}` is not representable as a Rust identifier; \
         symbols with such names must be filtered or mangled before emission"
    );
    if let Some(renamed) = non_raw_able(name) {
        Ident::new(renamed, Span::call_site())
    } else if syn::parse_str::<Ident>(name).is_ok() {
        Ident::new(name, Span::call_site())
    } else {
        Ident::new_raw(name, Span::call_site())
    }
}

pub(crate) fn dir_segment(name: &str) -> String {
    match non_raw_able(name) {
        Some(renamed) => renamed.to_string(),
        None => name.to_string(),
    }
}

pub(crate) fn pascal_case(s: &str) -> String {
    s.split('_')
        .filter(|seg| !seg.is_empty())
        .map(|seg| {
            let mut chars = seg.chars();
            match chars.next() {
                Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect()
}

fn non_raw_able(name: &str) -> Option<&'static str> {
    match name {
        "crate" => Some("crate_"),
        "self" => Some("self_"),
        "Self" => Some("Self_"),
        "super" => Some("super_"),
        "_" => Some("_1"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_names_pass_through() {
        assert_eq!(ident("hello_world").to_string(), "hello_world");
        assert_eq!(dir_segment("hello_world"), "hello_world");
    }

    #[test]
    fn keywords_become_raw_idents_but_plain_dir_segments() {
        assert_eq!(ident("type").to_string(), "r#type");
        assert_eq!(ident("fn").to_string(), "r#fn");
        assert_eq!(dir_segment("type"), "type");
    }

    #[test]
    fn non_raw_able_keywords_get_trailing_underscore() {
        assert_eq!(ident("self").to_string(), "self_");
        assert_eq!(ident("crate").to_string(), "crate_");
        assert_eq!(ident("Self").to_string(), "Self_");
        assert_eq!(ident("super").to_string(), "super_");
        assert_eq!(dir_segment("self"), "self_");
    }

    #[test]
    #[should_panic(expected = "not representable as a Rust identifier")]
    fn digit_leading_name_is_a_generator_bug() {
        let _ = ident("3d_shape");
    }
}
