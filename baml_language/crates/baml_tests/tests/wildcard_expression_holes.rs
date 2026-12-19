use baml_tests::baml_test;
use bex_engine::BexExternalValue;

const TIMEOUT_HELPERS: &str = r#"
function with_timeout<T>(millis: int, f: () -> T) -> T {
    let work = spawn { f() };
    let timer = spawn {
        baml.sys.sleep(baml.time.Duration.from_milliseconds(millis));
        work.cancel();
        throw TimeoutError { message: `Operation timed out after ${millis} milliseconds` };
    };
    let result = baml.future.race<T, _>([work, timer]);
    await result
}

class TimeoutError {
    message: string,

    implements baml.ToString {
        function to_string(self) -> string throws never {
            return self.message;
        }
    }
}
"#;

#[tokio::test]
#[ignore = "`_` type inference is not supported — every `_` is a hard error (E0147). Un-ignore if `_` expression-position inference is implemented."]
async fn wildcard_turbofish_race_work_wins() {
    let src = format!(
        "{TIMEOUT_HELPERS}\nfunction main() -> int {{\n  with_timeout(1000, () -> {{ 42 }})\n}}\n"
    );
    let out = baml_test!(&src);
    assert!(
        matches!(out.result, Ok(BexExternalValue::Int(42))),
        "expected 42, got {:?}",
        out.result
    );
}

#[tokio::test]
#[ignore = "`_` type inference is not supported — every `_` is a hard error (E0147). Un-ignore if `_` expression-position inference is implemented."]
async fn wildcard_turbofish_race_timer_fires() {
    let src = format!(
        "{TIMEOUT_HELPERS}\nfunction main() -> int {{\n  with_timeout(1, () -> {{ baml.sys.sleep(baml.time.Duration.from_milliseconds(1000)); 7 }})\n}}\n"
    );
    let out = baml_test!(&src);
    assert!(
        out.result.is_err(),
        "expected the timeout error to surface, got {:?}",
        out.result
    );
    let msg = format!("{:?}", out.result);
    assert!(
        msg.contains("timed out"),
        "expected the TimeoutError message, got {msg}"
    );
}

#[tokio::test]
#[ignore = "`_` type inference is not supported — every `_` is a hard error (E0147). Un-ignore if `_` expression-position inference is implemented."]
async fn wildcard_object_ctor_infers_from_field() {
    let src = r#"
class Box<T> { v T }
function main() -> int { let b = Box<_> { v: 5 }; b.v }
"#;
    let out = baml_test!(src);
    assert!(
        matches!(out.result, Ok(BexExternalValue::Int(5))),
        "expected 5, got {:?}",
        out.result
    );
}

#[tokio::test]
#[ignore = "`_` type inference is not supported — every `_` is a hard error (E0147). Un-ignore if `_` expression-position inference is implemented."]
async fn wildcard_object_ctor_mixed_partial() {
    let src = r#"
class Pair<A, B> { a A  b B }
function main() -> string { let p = Pair<int, _> { a: 1, b: "hi" }; p.b }
"#;
    let out = baml_test!(src);
    assert!(
        matches!(out.result, Ok(BexExternalValue::String(ref s)) if s == "hi"),
        "expected \"hi\", got {:?}",
        out.result
    );
}

#[tokio::test]
#[ignore = "`_` type inference is not supported — every `_` is a hard error (E0147). Un-ignore if `_` expression-position inference is implemented."]
async fn wildcard_object_ctor_nested_hole() {
    let src = r#"
class Box<T> { v T }
function main() -> int { let b = Box<Box<_>> { v: Box<int> { v: 5 } }; b.v.v }
"#;
    let out = baml_test!(src);
    assert!(
        matches!(out.result, Ok(BexExternalValue::Int(5))),
        "expected 5, got {:?}",
        out.result
    );
}

#[tokio::test]
#[ignore = "`_` type inference is not supported — every `_` is a hard error (E0147). Un-ignore if `_` expression-position inference is implemented."]
async fn wildcard_object_ctor_phantom_param_recovers() {
    let src = r#"
class Phantom<T> { label string }
function main() -> string { let p = Phantom<_> { label: "hi" }; p.label }
"#;
    let out = baml_test!(src);
    assert!(
        matches!(out.result, Ok(BexExternalValue::String(ref s)) if s == "hi"),
        "expected \"hi\", got {:?}",
        out.result
    );
}
