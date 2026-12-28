//! Checks that the generated files of the `std_*` crates are up to date with the
//! BAML standard library. With `BAML_SYNC_STD_CRATES=1`, it writes them instead.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    process::Command,
};

use baml_base::LangPackage;
use baml_compiler2_emit::OptLevel;
use baml_compiler2_hir::package::lang_roots;
use baml_compiler2_hir_ty::package_interface::export_interface;
use baml_compiler2_mir::lower_package_local;
use baml_db::ProjectDatabase;
use baml_rust_workspace::std_crates;
use baml_tests::engine::TestDbExt;

#[test]
fn std_crates_match_baml_stdlib_bcu() {
    let mut db = ProjectDatabase::new();
    let _app = db.workspace(Path::new("/native-codegen-std-sync"));
    let lang_map = lang_roots(&db);
    let baml_root = lang_map
        .get(LangPackage::Baml)
        .expect("embedded `baml` stdlib root");
    let sap_root = lang_map
        .get(LangPackage::Sap)
        .expect("embedded `sap` stdlib root");
    let reflect_root = lang_map
        .get(LangPackage::Reflect)
        .expect("embedded `reflect` stdlib root");

    let bcu = lower_package_local(&db, baml_root, OptLevel::Zero)
        .as_ref()
        .expect("lower_package_local(baml) succeeds");
    let sap_bcu = lower_package_local(&db, sap_root, OptLevel::Zero)
        .as_ref()
        .expect("lower_package_local(sap) succeeds");
    let generated = std_crates::generate(bcu, sap_bcu, &export_interface(&db, reflect_root));

    let expected_crates: BTreeSet<String> = [
        "std_archive",
        "std_core",
        "std_crypto",
        "std_csv",
        "std_env",
        "std_fs",
        "std_glob",
        "std_http",
        "std_io",
        "std_json",
        "std_net",
        "std_process",
        "std_random",
        "std_regex",
        "std_sap",
        "std_sys",
        "std_time",
        "std_toml",
        "std_url",
        "std_ws",
        "std_yaml",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    let actual_crates: BTreeSet<String> = generated.crates.keys().cloned().collect();
    assert_eq!(
        actual_crates, expected_crates,
        "every stdlib rust item must target one of the 21 std_* crates (or baml_runtime)"
    );

    let crates_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates dir")
        .to_path_buf();
    #[allow(clippy::disallowed_methods)]
    let sync = std::env::var("BAML_SYNC_STD_CRATES").is_ok_and(|v| v == "1");

    let format_with_rustfmt = |src: &str, path: &Path| -> String {
        use std::io::Write as _;
        let mut child = Command::new("rustfmt")
            .args([
                "--edition",
                "2024",
                "--style-edition",
                "2024",
                "--config",
                "imports_granularity=Crate",
                "--config",
                "group_imports=StdExternalCrate",
            ])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap_or_else(|e| panic!("failed to spawn rustfmt for {}: {e}", path.display()));
        child
            .stdin
            .as_mut()
            .expect("stdin")
            .write_all(src.as_bytes())
            .expect("write to rustfmt stdin");
        let output = child.wait_with_output().expect("wait for rustfmt");
        assert!(
            output.status.success(),
            "rustfmt failed for {}:\n{}",
            path.display(),
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).expect("rustfmt stdout is UTF-8")
    };

    let check_or_write = |path: &Path, expected: &str| {
        let formatted_expected = format_with_rustfmt(expected, path);
        if sync {
            std::fs::write(path, &formatted_expected)
                .unwrap_or_else(|e| panic!("failed to write {}: {e}", path.display()));
        } else {
            let actual = std::fs::read_to_string(path)
                .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
            assert_eq!(
                actual,
                formatted_expected,
                "{} is out of date — run `BAML_SYNC_STD_CRATES=1 cargo test -p baml_tests --test native_codegen_e2e std_crates_match_baml_stdlib_bcu`",
                path.display()
            );
        }
    };

    check_or_write(
        &crates_dir.join("std_common_bindings/src/lib.rs"),
        &generated.common_bindings,
    );

    for (name, sources) in &generated.crates {
        let dir = crates_dir.join(name).join("src");
        check_or_write(&dir.join("bindings.rs"), &sources.bindings);
        check_or_write(&dir.join("glue.rs"), &sources.glue);
    }
}
