//! End-to-end integration tests compiling real `.baml` source through the full
//! compiler pipeline (`ProjectDatabase` -> `BcuModule` + `BcuMeta`) into
//! `baml_rust_workspace`, and verifying the generated `baml_native/` Cargo
//! workspace passes a real `cargo check --offline --workspace`!
//!
//! 1. `baml_source_multi_crate_pipeline_cargo_checks`: real `.baml` source using
//!    PR 1's `rust "<crate>"` syntax, `//rust:async`, `//rust:gc`, `rust class`,
//!    plain class methods, `throws`, enums, and `baml.panics.Panic`.
//! 2. `real_baml_stdlib_generates_and_cargo_checks`: stress-tests `baml_rust_workspace`
//!    across the ENTIRE real `baml` stdlib package (~458 real `rust function`s and
//!    ~30 `rust class`es) and runs `cargo check --offline --workspace` on the result!

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use baml_base::{LangPackage, Name, SourceRootKind};
use baml_bcu::{BcuMeta, BcuModule};
use baml_compiler_diagnostics::Severity;
use baml_compiler2_emit::OptLevel;
use baml_compiler2_hir::package::lang_roots;
use baml_compiler2_hir_ty::package_interface::export_interface;
use baml_compiler2_mir::lower_package_local;
use baml_db::{ProjectDatabase, SourceRootSpec, collect_compiler2_diagnostics};
use baml_rust_workspace::{
    CodegenOptions, RuntimeDepSpec, generate_single_crate_bundle, generate_workspace,
    sync_workspace_to_disk,
};
use baml_tests::engine::TestDbExt;
use tempfile::TempDir;

fn baml_native_rt_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates dir")
        .join("baml_native_rt")
}

fn run_cargo_check_offline(native_dir: &Path) {
    // Seed the generated workspace with the repo's Cargo.lock so `--offline`
    // resolves exact cached crate versions instead of failing when crates.io
    // publishes newer semver-compatible patches not present in the offline cache.
    let workspace_lock = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.lock");
    fs::copy(&workspace_lock, native_dir.join("Cargo.lock")).unwrap_or_else(|e| {
        panic!(
            "failed to copy {} into {}: {e}",
            workspace_lock.display(),
            native_dir.display()
        )
    });

    let target_dir = native_dir.join("target");
    let output = Command::new("cargo")
        .arg("check")
        .arg("--offline")
        .arg("--workspace")
        .current_dir(native_dir)
        .env("CARGO_TARGET_DIR", &target_dir)
        .output()
        .expect("failed to invoke cargo");

    if !output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        panic!(
            "cargo check --offline --workspace failed in {}\n--- STDOUT ---\n{stdout}\n--- STDERR ---\n{stderr}",
            native_dir.display()
        );
    }
}

/// Resolve every `Locator` in `bcu.dependencies` to its `BcuMeta` from `db`.
fn collect_dep_metas(
    db: &ProjectDatabase,
    pkg_root: baml_base::SourceRoot,
    bcu: &BcuModule,
) -> Vec<BcuMeta> {
    let resolver =
        baml_compiler2_mir::BcuResolver::new(db, pkg_root, bcu).expect("BcuResolver::new");
    (0..bcu.dependencies.len())
        .map(|idx| {
            let slot = baml_type::wire::DepSlot::of_dependency_index(idx);
            let dep_root = resolver
                .resolve_slot(slot)
                .unwrap_or_else(|| panic!("unresolved dep slot {}", slot.0));
            export_interface(db, dep_root)
        })
        .collect()
}

#[test]
fn baml_source_multi_crate_pipeline_cargo_checks() {
    let mut db = ProjectDatabase::new();
    let pkg_root = db
        .add_source_root(
            SourceRootSpec::new("<builtin>/native_pkg", SourceRootKind::Stdlib)
                .named(Name::new("native_pkg")),
        )
        .expect("add stdlib root");

    db.file(
        "<builtin>/native_pkg/main.baml",
        r#"
enum Mode {
    Fast
    Safe
}

class Point {
    x: int,
    y: int,

    rust function origin() -> Point
    rust "fast" function dist_sq(self) -> int
}

class ParseError {
    msg: string,
}

class OverflowError {
    limit: int,
}

rust function gcd(a: int, b: int) -> int

rust function parse_point(text: string, mode: Mode) -> Point throws ParseError

rust function checked_sum(a: int, b: int) -> int throws ParseError | OverflowError

//baml:effects none
//rust:async
rust "http" function fetch_len(url: string) -> int throws ParseError

rust "fast" class Counter {
    rust function new(start: int) -> Counter
    rust function inc(self, delta: int) -> int
    //baml:effects none
    //rust:async
    rust function load(self, tag: string) -> string throws ParseError
}

rust "fast" function limit(start: int) -> int throws Counter

rust "fast" function checked_counter(start: int) -> Counter throws Counter

rust "slow" class Gauge {}

rust "slow" function gauge_limit(start: int) -> int throws Gauge

//rust:gc
rust function inspect_any(x: unknown) -> unknown

//baml:dispatches none
//rust:gc
//rust:async
rust function call_dynamic(x: unknown) -> unknown throws unknown
"#,
    );

    let diags = collect_compiler2_diagnostics(&db);
    let errors: Vec<_> = diags
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(errors.is_empty(), "expected zero errors, got: {errors:#?}");

    let bcu = lower_package_local(&db, pkg_root, OptLevel::Zero)
        .as_ref()
        .expect("lower_package_local succeeds");
    let dep_metas_owned = collect_dep_metas(&db, pkg_root, bcu);
    let dep_metas: Vec<&BcuMeta> = dep_metas_owned.iter().collect();

    let opts = CodegenOptions {
        runtime_dep: RuntimeDepSpec::Path(baml_native_rt_path()),
        external_crates: BTreeSet::new(),
        emit_scaffolds: true,
        implicit_gc_fallback: false,
        lang_package: None,
    };

    let ws = generate_workspace("native_pkg", bcu, &dep_metas, &opts)
        .expect("generate_workspace succeeds in strict mode");

    // A same-crate `rust class` thrown from an owned sync function is boxed by the glue.
    let glue_fast = &ws.generated_files[Path::new("generated/glue_fast/src/lib.rs")];
    assert_eq!(
        glue_fast.matches("write_raw_result_with").count(),
        2,
        "{glue_fast}"
    );
    let glue_slow = &ws.generated_files[Path::new("generated/glue_slow/src/lib.rs")];
    assert_eq!(
        glue_slow.matches("write_raw_result_with").count(),
        1,
        "{glue_slow}"
    );

    let tmp = TempDir::new().unwrap();
    let native_dir = tmp.path().join("baml_native");
    sync_workspace_to_disk(&native_dir, &ws).expect("sync_workspace_to_disk");

    run_cargo_check_offline(&native_dir);
}

#[test]
fn real_baml_stdlib_generates_and_cargo_checks() {
    let mut db = ProjectDatabase::new();
    let _app = db.workspace(Path::new("/native-codegen-stdlib"));
    let lang_map = lang_roots(&db);
    let baml_root = lang_map
        .get(LangPackage::Baml)
        .expect("embedded `baml` stdlib root");

    let bcu = lower_package_local(&db, baml_root, OptLevel::Zero)
        .as_ref()
        .expect("lower_package_local(baml) succeeds");
    let dep_metas_owned = collect_dep_metas(&db, baml_root, bcu);
    let dep_metas: Vec<&BcuMeta> = dep_metas_owned.iter().collect();

    // Sanity check: real `baml` stdlib has hundreds of `rust function`s.
    let rust_fn_count = bcu
        .funcs
        .locals()
        .iter()
        .filter(|lf| {
            matches!(
                lf.body.kind,
                baml_bcu::mir::MirFunctionKind::Builtin { rust: Some(_), .. }
            )
        })
        .count();
    assert!(
        rust_fn_count > 200,
        "expected >200 stdlib rust functions, found {rust_fn_count}"
    );

    let opts = CodegenOptions {
        runtime_dep: RuntimeDepSpec::Path(baml_native_rt_path()),
        external_crates: BTreeSet::new(),
        emit_scaffolds: true,
        // Some stdlib functions have not yet been migrated to explicit `//rust:gc`
        // for BEP-092 v4 owned-vs-gc rules; promote them cleanly to stress-test all ~458 fns.
        implicit_gc_fallback: true,
        lang_package: Some(LangPackage::Baml),
    };

    let ws = generate_workspace("baml", bcu, &dep_metas, &opts)
        .expect("generate_workspace(baml_std) succeeds");

    // Verify stdlib panics made it into `common_bindings`.
    let common_src = &ws.generated_files[Path::new("generated/common_bindings/src/lib.rs")];
    assert!(common_src.contains("DivisionByZero("));
    assert!(common_src.contains("IndexOutOfBounds("));

    let tmp = TempDir::new().unwrap();
    let native_dir = tmp.path().join("baml_native");
    sync_workspace_to_disk(&native_dir, &ws).expect("sync_workspace_to_disk");

    // Compile the ENTIRE generated `baml` stdlib `baml_native/` workspace with rustc!
    run_cargo_check_offline(&native_dir);
}

#[test]
fn std_crates_match_baml_stdlib_bcu() {
    let mut db = ProjectDatabase::new();
    let _app = db.workspace(Path::new("/native-codegen-std-sync"));
    let lang_map = lang_roots(&db);
    let baml_root = lang_map
        .get(LangPackage::Baml)
        .expect("embedded `baml` stdlib root");

    let bcu = lower_package_local(&db, baml_root, OptLevel::Zero)
        .as_ref()
        .expect("lower_package_local(baml) succeeds");
    let dep_metas_owned = collect_dep_metas(&db, baml_root, bcu);
    let dep_metas: Vec<&BcuMeta> = dep_metas_owned.iter().collect();

    let opts = CodegenOptions {
        runtime_dep: RuntimeDepSpec::Path(baml_native_rt_path()),
        external_crates: BTreeSet::from(["baml_runtime".to_string()]),
        emit_scaffolds: true,
        implicit_gc_fallback: true,
        lang_package: Some(LangPackage::Baml),
    };

    let bundle =
        generate_single_crate_bundle("baml", "std_common_bindings", bcu, &dep_metas, &opts)
            .expect("generate_single_crate_bundle(baml) succeeds");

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
    let actual_crates: BTreeSet<String> = bundle.crates.keys().cloned().collect();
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
        &bundle.common_lib_rs,
    );

    for (name, sources) in &bundle.crates {
        let dir = crates_dir.join(name).join("src");
        check_or_write(&dir.join("bindings.rs"), &sources.bindings_rs);
        check_or_write(&dir.join("glue.rs"), &sources.glue_rs);
        let lib_path = dir.join("lib.rs");
        if sync {
            let is_placeholder = std::fs::read_to_string(&lib_path)
                .map(|s| s.trim() == "// placeholder")
                .unwrap_or(true);
            if is_placeholder {
                std::fs::write(&lib_path, &sources.scaffold_rs)
                    .unwrap_or_else(|e| panic!("failed to write {}: {e}", lib_path.display()));
            }
        }
    }
}
