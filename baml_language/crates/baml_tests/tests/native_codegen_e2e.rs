//! End-to-end integration tests compiling real `.baml` source through the full
//! compiler pipeline (`ProjectDatabase` -> `BcuModule` + `BcuMeta`) into
//! `baml_rust_workspace`, and verifying the generated `baml_native/` Cargo
//! workspace passes a real `cargo check --offline --workspace`!
//!
//! 1. `baml_source_multi_crate_pipeline_cargo_checks`: real `.baml` source using
//!    PR 1's `rust "<crate>"` syntax, `//rust:async`, `//rust:gc`, `rust class`,
//!    plain class methods, `throws`, enums, and `baml.errors.Panic`.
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
use baml_compiler2_hir::package::{edge_table, lang_roots};
use baml_compiler2_hir_ty::package_interface::export_interface;
use baml_compiler2_mir::lower_package_local;
use baml_db::{ProjectDatabase, SourceRootSpec, collect_compiler2_diagnostics};
use baml_rust_workspace::{
    CodegenOptions, RuntimeDepSpec, generate_workspace, sync_workspace_to_disk,
};
use baml_tests::engine::TestDbExt;
use baml_type::wire::Locator;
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
    let lang_map = lang_roots(db);
    let mut slot_roots: Vec<baml_base::SourceRoot> = Vec::with_capacity(bcu.dependencies.len() + 1);
    slot_roots.push(pkg_root);

    let mut metas = Vec::with_capacity(bcu.dependencies.len());
    for loc in &bcu.dependencies {
        let dep_root = match loc {
            Locator::Prelude(lp) => lang_map.get(*lp).unwrap_or_else(|| {
                panic!("missing lang root for prelude {lp:?}");
            }),
            Locator::Direct { edge, .. } => edge_table(db, pkg_root)
                .iter()
                .find(|(e, _)| e == edge)
                .map(|(_, r)| *r)
                .unwrap_or_else(|| panic!("missing direct edge `{edge}`")),
            Locator::Transitive { via, edge } => {
                let via_root = slot_roots[via.0 as usize];
                edge_table(db, via_root)
                    .iter()
                    .find(|(e, _)| e == edge)
                    .map(|(_, r)| *r)
                    .unwrap_or_else(|| panic!("missing transitive edge `{edge}` via {via:?}"))
            }
        };
        slot_roots.push(dep_root);
        metas.push(export_interface(db, dep_root));
    }
    metas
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
    };

    let ws = generate_workspace("native_pkg", bcu, &dep_metas, &opts)
        .expect("generate_workspace succeeds in strict mode");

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
