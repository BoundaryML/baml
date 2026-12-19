use baml_tests::baml_test;
use bex_engine::BexExternalValue;

fn union_payload<E: std::fmt::Debug>(result: &Result<BexExternalValue, E>) -> &BexExternalValue {
    match result {
        Ok(BexExternalValue::Union { value, .. }) => value,
        other => panic!("expected Ok(Union), got: {other:?}"),
    }
}

#[tokio::test]
async fn test_host_int_is_not_a_float() {
    const BAML: &str = r#"
        function DoubleOrEcho(x: float | string) -> float | string {
            if (x is float) { x * 2.0 } else { x }
        }
    "#;

    let from_int = baml_test!(
        baml: BAML,
        entry: "DoubleOrEcho",
        args: { "x" => BexExternalValue::Int(7) },
    );
    let Err(err) = &from_int.result else {
        panic!("expected a type mismatch, got: {:?}", from_int.result);
    };
    let msg = format!("{err:?}");
    assert!(
        msg.contains("Value of type 'int' does not match the declared type `float | string`"),
        "expected a union mismatch, got: {msg}"
    );

    let from_float = baml_test!(
        baml: BAML,
        entry: "DoubleOrEcho",
        args: { "x" => BexExternalValue::Float(7.0) },
    );
    assert_eq!(
        union_payload(&from_float.result),
        &BexExternalValue::Float(14.0)
    );

    let from_string = baml_test!(
        baml: BAML,
        entry: "DoubleOrEcho",
        args: { "x" => BexExternalValue::String("hi".into()) },
    );
    assert_eq!(
        union_payload(&from_string.result),
        &BexExternalValue::String("hi".into())
    );
}

fn which_member_src(union: &str) -> String {
    let arms: String = union
        .split('|')
        .map(str::trim)
        .map(|member| format!("                let v: {member} => \"{member}\",\n"))
        .collect();
    format!(
        r#"
        function WhichMember(x: {union}) -> string {{
            match (x) {{
{arms}            }}
        }}
    "#
    )
}

async fn member_for_host_int(union: &str) -> Result<BexExternalValue, String> {
    let output = baml_test!(
        baml: &which_member_src(union),
        entry: "WhichMember",
        args: { "x" => BexExternalValue::Int(7) },
    );
    output.result.map_err(|err| format!("{err:?}"))
}

#[tokio::test]
async fn test_host_int_lands_on_the_int_member_wherever_it_is_declared() {
    for union in ["int | float | bigint", "float | bigint | int"] {
        assert_eq!(
            member_for_host_int(union).await,
            Ok(BexExternalValue::String("int".into())),
            "in `{union}`"
        );
    }
}

#[tokio::test]
async fn test_host_int_is_refused_by_a_numeric_union_without_int() {
    for union in ["bigint | float", "float | bigint"] {
        let err = member_for_host_int(union)
            .await
            .expect_err("a host int is neither a bigint nor a float");
        assert!(
            err.contains("Value of type 'int' does not match the declared type"),
            "in `{union}`: {err}"
        );
    }
}
