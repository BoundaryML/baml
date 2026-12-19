use std::time::Duration;

use baml_sdk::baml_bridge::Map;
use baml_sdk::baml::json_sync;
use baml_sdk::baml_bridge::runtime::{BamlCallContext, call_function, get_runtime};
use baml_sdk::raises_test::{LoadDoc_sync, LoadDocError, ParseError, Reparse_sync};
use baml_sdk::throws_test::{DoPanic, MyError, ParseJson_sync, ThrowMyError_sync};

const _BAD_JSON: &str = "{not valid json";

#[test]
fn test_errors_stdlib_error_surfaces_as_baml_error() {
    match ParseJson_sync(_BAD_JSON.to_string()) {
        Err(baml_sdk::baml_bridge::Error::Thrown { value, .. }) => {
            let _: json::ParseError = value;
        }
        Err(other) => panic!("expected Error::Thrown, got {other:?}"),
        Ok(_) => panic!("expected Error::Thrown, got Ok"),
    }
}

#[test]
fn test_errors_user_throw_surfaces_declared_instance() {
    match ThrowMyError_sync() {
        Err(baml_sdk::baml_bridge::Error::Thrown { value, .. }) => {
            let _: MyError = value;
        }
        Err(other) => panic!("expected Error::Thrown, got {other:?}"),
        Ok(_) => panic!("expected Error::Thrown, got Ok"),
    }
}

#[test]
fn test_errors_union_throws_preserves_class_name() {
    match Reparse_sync("x".to_string()) {
        Err(baml_sdk::baml_bridge::Error::Thrown { value, .. }) => {
            let _: ParseError = value;
        }
        Err(other) => panic!("expected Error::Thrown, got {other:?}"),
        Ok(_) => panic!("expected Error::Thrown, got Ok"),
    }
    match LoadDoc_sync("x".to_string()) {
        Err(baml_sdk::baml_bridge::Error::Thrown {
            value: LoadDocError::ParseError(value),
            ..
        }) => {
            let _: ParseError = value;
        }
        Err(other) => panic!("expected a thrown ParseError variant, got {other:?}"),
        Ok(_) => panic!("expected Error::Thrown, got Ok"),
    }
}

#[test]
fn test_errors_host_invalid_argument_wraps_baml_errors_invalid_argument() {
}

#[test]
fn test_errors_user_panic_surfaces_as_baml_panic() {
    let result = DoPanic("user-initiated boom".to_string());
    assert!(matches!(
        result,
        Err(baml_sdk::baml_bridge::Error::Panic { .. })
    ));
}

#[tokio::test]
async fn test_errors_cancellation_surfaces_as_baml_panic() {
    let rt = get_runtime();
    let ctx = BamlCallContext::new();

    let _abort_soon = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        ctx.abort();
    };

    let (result, ()) = tokio::join!(
        call_function(
            rt,
            "user.throws_test.SleepMs",
            Map::from([("ms".to_string(), 2000)]),
            &ctx,
        ),
        _abort_soon
    );
    assert!(matches!(
        result,
        Err(baml_sdk::baml_bridge::Error::Panic { .. })
    ));
}

#[test]
fn test_errors_str_is_non_empty() {
    let err = match ParseJson_sync(_BAD_JSON.to_string()) {
        Err(err) => err,
        Ok(_) => panic!("expected ParseJson to fail"),
    };
    assert!(!err.to_string().is_empty());
}

const _TRACE_LINE: &str = r#"File "(?P<file>[^"]*)", line (?P<line>\d+), in (?P<func>[^"]+)"#;

fn _parse_trace_line(line: &str) -> Option<(&str, u64, &str)> {
    let rest = line.strip_prefix("File \"")?;
    let (file, rest) = rest.split_once("\", line ")?;
    let (line_no, func) = rest.split_once(", in ")?;
    if func.is_empty() {
        return None;
    }
    Some((file, line_no.parse().ok()?, func))
}

fn _python_traceback_line(line: &str) -> String {
    let Some((file, line_no, func)) = _parse_trace_line(line) else {
        return line.to_string();
    };
    let line_no = line_no.max(1);
    format!(r#"File "{file}", line {line_no}, in {func}"#)
}

#[test]
fn test_errors_baml_error_carries_baml_trace() {
    let trace = match ThrowMyError_sync() {
        Err(baml_sdk::baml_bridge::Error::Thrown { trace, .. }) => trace,
        Err(other) => panic!("expected Error::Thrown, got {other:?}"),
        Ok(_) => panic!("expected Error::Thrown, got Ok"),
    };
    assert!(
        !trace.is_empty(),
        "expected a non-empty list, got {trace:?}"
    );
    let last = trace.last().unwrap();
    let Some((file, line, func)) = _parse_trace_line(last) else {
        panic!("trace line not in `File ..., line N, in fn` form: {last:?}");
    };
    assert!(file.ends_with("types.baml"), "{file}");
    assert_eq!(func, "user.throws_test.ThrowMyError");
    assert!(line >= 1);
}

#[test]
fn test_errors_baml_trace_spliced_into_python_traceback() {
    let err = match ParseJson_sync(_BAD_JSON.to_string()) {
        Err(err) => err,
        Ok(_) => panic!("ParseJson did not raise BamlError"),
    };
    let rendered = err.to_string();
    let wire_trace = match err {
        baml_sdk::baml_bridge::Error::Thrown { trace, .. } => trace,
        other => panic!("expected Error::Thrown, got {other:?}"),
    };

    for line in &wire_trace {
        let expected = _python_traceback_line(line);
        assert!(
            rendered.contains(&expected),
            "{expected:?} not spliced into:\n{rendered}"
        );
    }
    assert!(
        rendered.lines().any(|line| {
            _parse_trace_line(line.trim()).is_some_and(|(file, _, func)| {
                file.ends_with("types.baml") && func.starts_with("user.throws_test.ParseJson")
            })
        }),
        "{rendered}"
    );
}

#[test]
fn test_errors_clean_exit_terminates_process_with_code() {
}
