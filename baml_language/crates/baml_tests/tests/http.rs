//! A `baml.http`-adjacent check that needs the Rust harness.
//!
//! `baml.url` is native-only; this pins that the legacy VM reports calling it
//! as a managed engine error instead of panicking. That error is not a BAML
//! throw — no `catch` sees it, and under `baml test` it aborts the whole run —
//! so only the host can observe it.

use baml_tests::baml_test;

#[tokio::test]
async fn legacy_vm_baml_url_returns_managed_error_instead_of_panicking() {
    // `baml.url` is native-only (`--native`); invoking it on the legacy VM must
    // return a managed error rather than unwinding a Rust panic.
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
