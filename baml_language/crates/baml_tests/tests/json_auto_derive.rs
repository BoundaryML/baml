use baml_tests::baml_test;
use bex_engine::BexExternalValue;

#[tokio::test]
async fn no_synthesized_json_methods_in_bytecode() {
    let source = r#"
        class User { name string  age int }
        function main() -> int {
            let u: User = User { name: "Ada", age: 30 };
            u.age
        }
    "#;
    let output = baml_test!(source);
    assert!(
        !output.bytecode.contains("to_json"),
        "no synthesized to_json should appear:\n{}",
        output.bytecode
    );
    assert!(
        !output.bytecode.contains("from_json"),
        "no synthesized from_json should appear:\n{}",
        output.bytecode
    );
    assert_eq!(output.result, Ok(BexExternalValue::Int(30)));
}

#[tokio::test]
async fn no_synthesized_json_methods_even_with_show_auto_derive() {
    let source = r#"
        class User { name string  age int }
        function main() -> int { 1 }
    "#;
    let output = baml_test!(baml: source, show_auto_derive: true);
    assert!(
        !output.bytecode.contains("from_json"),
        "from_json is a sugar, not auto-derived; none should appear:\n{}",
        output.bytecode
    );
    assert!(
        !output.bytecode.contains("to_json"),
        "to_json is a sugar, not auto-derived; none should appear:\n{}",
        output.bytecode
    );
}
