//! The link half of the AOT end-to-end tests, shared by the native
//! (`cranelift_e2e.rs`) and WebAssembly (`wasm_compile_e2e.rs`) backends:
//! BAML source -> `ProjectDatabase` -> `.bmeta` + `.bcu` bytes -> `drop(db)`
//! -> `baml_mir_linker::link` + `optimize`.

#![allow(dead_code)] // Each test binary uses a subset.

use std::{collections::HashMap, path::Path};

use baml_base::{Name, SourceRoot};
use baml_bcu::{BcuMeta, BcuModule, FuncId, FuncKey, mir::OptLevel};
use baml_compiler_diagnostics::Severity;
use baml_compiler2_hir::package::{edge_table, lang_roots, program_order, world_roots};
use baml_compiler2_hir_ty::{package_interface::export_interface, render::Viewpoint};
use baml_compiler2_mir::lower_package_local;
use baml_db::{ProjectDatabase, collect_compiler2_diagnostics};
use baml_mir_linker::{LinkedMirProgram, MirPackageInput, PackageEdge, PackageIdx, PackageKind};
use baml_tests::engine::TestDbExt;

/// Pure POD serialized package carried across `drop(db)`.
pub struct SerializedPackage {
    pub kind: PackageKind,
    pub name: Name,
    pub edges: Vec<PackageEdge>,
    pub meta_bytes: Vec<u8>,
    pub bcu_bytes: Vec<u8>,
}

/// Compiles a single-package BAML source string through the full drop-Salsa
/// `.bmeta` + `.bcu` -> `baml_mir_linker::link` + `optimize` pipeline.
pub fn link_single_package(source: &str, opt: OptLevel) -> LinkedMirProgram {
    let (serialized, root_idx) = {
        let mut db = ProjectDatabase::new();
        let app = db.workspace(Path::new("/cranelift-e2e-app"));
        db.file("main.baml", source);

        let errors: Vec<_> = collect_compiler2_diagnostics(&db)
            .into_iter()
            .filter(|d| d.severity == Severity::Error)
            .collect();
        assert!(
            errors.is_empty(),
            "BAML fixture should have zero diagnostics:\n{errors:#?}"
        );

        serialize_world_and_drop_db(db, app)
    };
    decode_and_link(serialized, root_idx, opt)
}

/// Serializes all packages in `db` to raw `.bmeta` + `.bcu` artifact bytes and
/// drops `db` before returning.
pub fn serialize_world_and_drop_db(
    db: ProjectDatabase,
    app: SourceRoot,
) -> (Vec<SerializedPackage>, PackageIdx) {
    let mut raw_roots: Vec<SourceRoot> = Vec::new();
    for &pkg in world_roots(&db, app) {
        if pkg != app && pkg.files(&db).is_empty() && pkg.interface(&db).is_none() {
            continue;
        }
        raw_roots.push(pkg);
    }
    let ordered_roots = program_order(&db, app, &raw_roots);
    let root_to_idx: HashMap<SourceRoot, PackageIdx> = ordered_roots
        .iter()
        .enumerate()
        .map(|(i, &r)| (r, PackageIdx::new(u32::try_from(i).expect("idx fits u32"))))
        .collect();
    let root_idx = root_to_idx[&app];

    let lang = lang_roots(&db);
    let viewpoint = Viewpoint::user_facing(&db, app);

    let mut serialized = Vec::with_capacity(ordered_roots.len());
    for &pkg in &ordered_roots {
        let meta = export_interface(&db, pkg);
        let module = lower_package_local(&db, pkg, OptLevel::Zero)
            .as_ref()
            .unwrap_or_else(|e| panic!("O0 MIR lowering failed: {e:?}"));

        let meta_bytes = meta.encode_artifact().expect("encode BcuMeta");
        let bcu_bytes = module.encode_artifact().expect("encode BcuModule");

        let kind = match lang.package_of(pkg) {
            Some(language) => PackageKind::Language(language),
            None => PackageKind::Ordinary,
        };
        let name = viewpoint.display_label(pkg);
        let mut edges = Vec::new();
        for (edge_name, target_root) in edge_table(&db, pkg) {
            if let Some(&target) = root_to_idx.get(target_root) {
                edges.push(PackageEdge {
                    name: edge_name.clone(),
                    target,
                });
            }
        }

        serialized.push(SerializedPackage {
            kind,
            name,
            edges,
            meta_bytes,
            bcu_bytes,
        });
    }

    drop(db);
    (serialized, root_idx)
}

/// 100% Salsa-free decoding, MIR linking, and post-link optimization.
pub fn decode_and_link(
    serialized: Vec<SerializedPackage>,
    root_idx: PackageIdx,
    opt: OptLevel,
) -> LinkedMirProgram {
    let decoded: Vec<(PackageKind, Name, Vec<PackageEdge>, BcuMeta, BcuModule)> = serialized
        .into_iter()
        .map(|pkg| {
            let meta = BcuMeta::decode_artifact(&pkg.meta_bytes).expect("decode BcuMeta");
            let module = BcuModule::decode_artifact(&pkg.bcu_bytes).expect("decode BcuModule");
            (pkg.kind, pkg.name, pkg.edges, meta, module)
        })
        .collect();

    let inputs: Vec<MirPackageInput<'_>> = decoded
        .iter()
        .map(
            |(kind, display_name, edges, meta, module)| MirPackageInput {
                display_name: display_name.clone(),
                kind: *kind,
                edges: edges.clone(),
                meta,
                module,
            },
        )
        .collect();

    let mut linked = baml_mir_linker::link(&inputs, root_idx).expect("MIR link succeeds");
    if opt != OptLevel::Zero {
        baml_mir_linker::optimize(&mut linked, opt);
    }
    linked
}

/// Finds the `FuncId` of a root-package free function by short name.
pub fn find_root_func(program: &LinkedMirProgram, name: &str) -> FuncId {
    let pkg = program.package(program.root_package);
    for raw in pkg.func_range.clone() {
        let fid = FuncId::new(raw);
        let (_, lf) = program.func(fid);
        if let FuncKey::Free(wire) = &lf.key
            && wire.namespace().is_empty()
            && wire.name().as_str() == name
        {
            return fid;
        }
    }
    panic!("root function `{name}` not found");
}

/// Links the `baml_src` test-suite files `rel_files` plus a driver function
/// `__cranelift_run_tests` that runs the suite's tests (skipping `excludes`)
/// and returns a summary.
pub fn link_baml_src_suite(
    suite_name: &str,
    rel_files: &[&str],
    excludes: &[&str],
    opt: OptLevel,
) -> LinkedMirProgram {
    let excludes_literal: String = excludes
        .iter()
        .map(|pat| format!("{pat:?}"))
        .collect::<Vec<_>>()
        .join(", ");
    let driver = format!(
        r#"
function __cranelift_run_tests() -> string {{
    let excludes: string[] = [{excludes_literal}];
    let report = testing.registry().run_filtered([], [], [], excludes, 1, 30000, [], [], "off", 1.0);
    let summary = "passed=" + report.passed.to_string()
        + " failed=" + report.failed.to_string()
        + " total=" + report.total.to_string();
    if (report.total == 0) {{
        throw ("NO TESTS DISCOVERED: " + summary);
    }}
    if (report.failed > 0) {{
        let details = "";
        for (let name in report.failed_names) {{
            details = details + "\nFAILED: " + name;
        }}
        for (let msg in report.messages) {{
            details = details + "\n" + msg;
        }}
        throw (summary + details);
    }}
    summary
}}
"#
    );

    link_baml_src_files_with_driver(suite_name, rel_files, &driver, opt)
}

/// Links the `baml_src` test-suite files `rel_files` plus `driver` (BAML
/// source for the entry function) as one package.
pub fn link_baml_src_files_with_driver(
    suite_name: &str,
    rel_files: &[&str],
    driver: &str,
    opt: OptLevel,
) -> LinkedMirProgram {
    let baml_src_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("baml_src");
    let (serialized, root_idx) = {
        let mut db = ProjectDatabase::new();
        let app = db.workspace(Path::new("/cranelift-baml-suite"));
        for &rel in rel_files {
            let full = baml_src_root.join(rel);
            let content = std::fs::read_to_string(&full)
                .unwrap_or_else(|e| panic!("failed to read {}: {e}", full.display()));
            db.file(rel, &content);
        }
        db.file("__cranelift_test_driver.baml", driver);

        let errors: Vec<_> = collect_compiler2_diagnostics(&db)
            .into_iter()
            .filter(|d| d.severity == Severity::Error)
            .collect();
        assert!(
            errors.is_empty(),
            "BAML suite `{suite_name}` should have zero compile diagnostics:\n{errors:#?}"
        );
        serialize_world_and_drop_db(db, app)
    };

    decode_and_link(serialized, root_idx, opt)
}
