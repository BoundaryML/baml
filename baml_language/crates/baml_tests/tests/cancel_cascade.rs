use baml_tests::baml_test;
use bex_engine::BexExternalValue;

#[tokio::test]
async fn fire_and_forget_error_does_not_replace_unrelated_await() {
    let output = baml_test!(
        r#"
        function boom() -> int throws baml.errors.Io {
            throw baml.errors.Io { message: "boom" }
        }
        function main() -> int {
            let _ = spawn { boom() };
            await spawn { 99 }
        }
        "#
    );
    assert_eq!(output.result, Ok(BexExternalValue::Int(99)));
}
