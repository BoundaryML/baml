use baml_tests::baml_test;
use bex_engine::BexExternalValue;
use num_bigint::BigInt;

fn refusal(result: &Result<BexExternalValue, impl std::fmt::Debug>) -> String {
    match result {
        Err(err) => format!("{err:?}"),
        Ok(value) => panic!("expected the call to be refused, got: {value:?}"),
    }
}

#[tokio::test]
async fn test_bigint_param_accepts_a_host_bigint_of_any_size() {
    let huge = BigInt::parse_bytes(b"99999999999999999999", 10).unwrap();
    let output = baml_test!(
        baml: r#"
        function PlusOne(x: bigint) -> bigint { x + 1n }
    "#,
        entry: "PlusOne",
        args: { "x" => BexExternalValue::Bigint(huge.clone()) },
    );
    assert_eq!(output.result, Ok(BexExternalValue::Bigint(huge + 1)));
}

#[tokio::test]
async fn test_bigint_param_refuses_a_host_int() {
    let output = baml_test!(
        baml: r#"
        function PlusOne(x: bigint) -> bigint { x + 1n }
    "#,
        entry: "PlusOne",
        args: { "x" => BexExternalValue::Int(42) },
    );
    let msg = refusal(&output.result);
    assert!(
        msg.contains("does not match the declared type `bigint`"),
        "expected a bigint mismatch, got: {msg}"
    );
}

#[tokio::test]
async fn test_int_param_refuses_a_host_bigint_of_any_size() {
    let huge = BigInt::parse_bytes(b"99999999999999999999", 10).unwrap();
    for bigint in [BigInt::from(42), huge] {
        let output = baml_test!(
            baml: r#"
            function Echo(x: int) -> int { x }
        "#,
            entry: "Echo",
            args: { "x" => BexExternalValue::Bigint(bigint.clone()) },
        );
        let msg = refusal(&output.result);
        assert!(
            msg.contains("does not match the declared type `int`"),
            "for {bigint}: expected an int mismatch, got: {msg}"
        );
    }
}

#[tokio::test]
async fn test_int_param_accepts_every_host_i64() {
    for int in [1_i64 << 62, -(1_i64 << 62) - 1, i64::MAX, i64::MIN] {
        let output = baml_test!(
            baml: r#"function Echo(x: int) -> int { x }"#,
            entry: "Echo",
            args: { "x" => BexExternalValue::Int(int) },
        );
        assert_eq!(output.result, Ok(BexExternalValue::Int(int)), "for {int}");
    }
}
