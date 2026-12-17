//! Windows-only atomic-replacement behavior the BAML corpus cannot set up: the
//! host must mark the destination read-only, or hold it open with a share mode
//! that withholds `FILE_SHARE_DELETE`, before the BAML program runs.
#![cfg(windows)]

use bex_external_types::BexExternalValue;

/// Read-only Windows destinations fail with a specific diagnostic instead of retrying.
#[tokio::test]
async fn atomic_replacement_rejects_read_only_windows_destinations() {
    let tmp = tempfile::tempdir().unwrap();
    let destination = tmp.path().join("config.toml");
    std::fs::write(&destination, "old").unwrap();
    let path = serde_json::to_string(&destination.to_string_lossy()).unwrap();
    let program = baml_test_support::compile_source(&format!(
        r#"
        function main() -> bool {{
            {{ baml.fs.write_atomic({path}, b"new"); false }} catch (e) {{
                baml.errors.Io {{ message }} => message.includes("read-only")
            }}
        }}
        "#,
    ));
    let mut permissions = std::fs::metadata(&destination).unwrap().permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(&destination, permissions.clone()).unwrap();
    let output =
        baml_tests::engine::run_compiled(program, "main", indexmap::IndexMap::new(), false).await;
    permissions.set_readonly(false);
    std::fs::set_permissions(&destination, permissions).unwrap();
    assert_eq!(output.result, Ok(BexExternalValue::Bool(true)));
    assert_eq!(std::fs::read_to_string(destination).unwrap(), "old");
}

#[tokio::test]
async fn atomic_replacement_waits_for_windows_readers_to_release_destination() {
    use std::{os::windows::fs::OpenOptionsExt, time::Duration};

    let tmp = tempfile::tempdir().unwrap();
    let destination = tmp.path().join("manifest.json");
    let signal = tmp.path().join("ready");
    std::fs::write(&destination, "old").unwrap();
    let path = serde_json::to_string(&destination.to_string_lossy()).unwrap();
    let ready = serde_json::to_string(&signal.to_string_lossy()).unwrap();
    let program = baml_test_support::compile_source(&format!(
        r#"
        function main() -> bool {{
            baml.fs.write({ready}, "ready");
            baml.fs.write_atomic({path}, b"new");
            baml.fs.read({path}) == "new"
        }}
        "#,
    ));
    // Allow other readers and writers, but withhold FILE_SHARE_DELETE until
    // the BAML program starts its replacement attempt.
    let reader = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0x1 | 0x2)
        .open(&destination)
        .unwrap();
    let release = std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !signal.exists() {
            assert!(std::time::Instant::now() < deadline, "writer did not start");
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(100));
        drop(reader);
    });
    let output =
        baml_tests::engine::run_compiled(program, "main", indexmap::IndexMap::new(), false).await;
    release.join().unwrap();
    assert_eq!(output.result, Ok(BexExternalValue::Bool(true)));
    assert_eq!(std::fs::read_to_string(destination).unwrap(), "new");
}
