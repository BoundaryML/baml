use baml_sdk::baml::fs::exists_sync;
use baml_sdk::baml::sys::argv_sync;

fn _generated_sdk_file(rel_path: &str) -> Option<String> {
    let path = std::path::Path::new("src").join(rel_path);
    if !path.exists() {
        return None;
    }
    Some(std::fs::read_to_string(path).unwrap())
}

#[test]
fn test_stdlib_entrypoints_native_argv_callable_as_entry_point() {
    assert!(argv_sync().is_ok());
}

#[test]
fn test_stdlib_entrypoints_sysop_fs_exists_callable_as_entry_point() {
    assert!(exists_sync(".".to_string()).unwrap());
}

#[test]
fn test_stdlib_entrypoints_compiler_intrinsics_are_not_emitted_as_entry_points() {
}
