use baml_sdk::baml_bridge::Error;
use baml_sdk::throws_test::{ErrorsParseErrorOrJsonParseError, ParseIntOrJson_sync};

fn classify(s: &str, as_int: bool) -> String {
    match ParseIntOrJson_sync(s.to_string(), as_int) {
        Ok(n) => format!("ok {n}"),
        Err(Error::Thrown { value, .. }) => match *value {
            ErrorsParseErrorOrJsonParseError::ErrorsParseError(_) => "int parse error".to_string(),
            ErrorsParseErrorOrJsonParseError::JsonParseError(_) => "json parse error".to_string(),
        },
        Err(other) => format!("unexpected: {other}"),
    }
}

#[test]
fn test_same_named_throws_ok_passes_through() {
    assert_eq!(classify("42", true), "ok 42");
}

#[test]
fn test_same_named_throws_selects_the_stdlib_parse_error() {
    assert_eq!(classify("4x", true), "int parse error");
}

#[test]
fn test_same_named_throws_selects_the_json_parse_error() {
    assert_eq!(classify("{", false), "json parse error");
}
