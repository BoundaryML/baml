use baml_compiler_diagnostics::Severity;
use baml_tests::stdlib_prefix::{check_user_files, setup_multi_file_db};

#[test]
fn a_builtin_looking_filename_does_not_grant_passthrough_privileges() {
    let db = setup_multi_file_db(&[(
        "<builtin>/forged.baml",
        "//baml:trace_passthrough\nfunction target() -> int { 1 }",
    )]);
    let messages: Vec<_> = check_user_files(&db)
        .into_iter()
        .filter(|diagnostic| diagnostic.severity == Severity::Error)
        .map(|diagnostic| diagnostic.message)
        .collect();
    assert!(
        messages
            .iter()
            .any(|message| message.contains("trace_passthrough")),
        "{messages:?}"
    );
}
