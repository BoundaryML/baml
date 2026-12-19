use baml_tests::baml_test;

#[tokio::test]
async fn legacy_vm_baml_url_returns_managed_error_instead_of_panicking() {
    let output = baml_test!(
        r#"
        function main() -> string {
            let u = baml.url.parse("https://example.com/a");
            u.as_str()
        }
        "#
    );
    let err = output
        .result
        .expect_err("legacy VM should return a managed error for baml.url");
    let msg = err.to_string();
    assert!(
        msg.contains("baml.url") && msg.contains("--native"),
        "expected native-only managed error for baml.url, got: {msg}"
    );
}
