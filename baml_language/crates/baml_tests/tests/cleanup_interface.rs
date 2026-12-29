//! Cross-package and `rust class` validation for `baml.Cleanup` (BEP-093 Part 3).
//!
//! Covers:
//! 4. Cross-package `.bmeta` / `.bcu` compilation, `in_class_only` enforcement,
//!    reflection, and GC finalization.
//! 5. A `rust class` cannot implement `baml.Cleanup` directly (E0196).
//!
//! Single-package declaration checks (`in_class_only` enforcement, `cleanup`
//! signature conformance, the explicit-call ban) live in
//! `projects/diagnostic_errors/cleanup_interface_*` and
//! `baml_src/cleanup/cleanup_signatures.baml`. Run-time finalizer semantics (GC
//! finalization, generic implementors, unrelated `cleanup` methods) and
//! reflection live in `baml_src/cleanup/`.

use std::path::Path;

use baml_compiler_diagnostics::{Diagnostic, DiagnosticId, Severity};
use baml_compiler2_emit::{OptLevel, emit_package};
use baml_compiler2_hir_ty::package_interface::{BcuMeta, export_interface};
use baml_db::{
    CheckedWorld, EmittedPackage, PackageCache, ProjectDatabase, collect_diagnostics,
    testing::assert_no_diagnostic_errors,
};
use baml_tests::engine::{TestDbExt, run_compiled};
use bex_engine::BexExternalValue;
use indexmap::IndexMap;

fn error_diagnostics_for(source: &str) -> Vec<Diagnostic> {
    let mut db = ProjectDatabase::new();
    db.workspace(Path::new("/cleanup-interface-test"));
    db.file("main.baml", source);
    collect_diagnostics(&db)
        .into_iter()
        .filter(|d| d.severity == Severity::Error)
        .collect()
}

fn assert_clean(source: &str) {
    let errs = error_diagnostics_for(source);
    assert!(
        errs.is_empty(),
        "expected no error diagnostics, got:\n{errs:#?}\nfor source:\n{source}"
    );
}

fn assert_has_code(source: &str, id: DiagnosticId) {
    let errs = error_diagnostics_for(source);
    assert!(
        errs.iter().any(|d| d.id == id),
        "expected diagnostic {id:?} ({}), got:\n{errs:#?}\nfor source:\n{source}",
        id.code()
    );
}

// ============================================================================
// 4. Cross-Package `.bmeta` / `.bcu` End-to-End Validation
// ============================================================================

struct ServedLib {
    root: baml_db::SourceRoot,
    emitted: EmittedPackage,
}

impl PackageCache for ServedLib {
    fn load(
        &self,
        _db: &dyn baml_compiler2_hir::Db,
        root: baml_db::SourceRoot,
        _opt: OptLevel,
    ) -> Option<EmittedPackage> {
        (root == self.root).then(|| self.emitted.clone())
    }

    fn store(
        &self,
        _db: &dyn baml_compiler2_hir::Db,
        _root: baml_db::SourceRoot,
        _opt: OptLevel,
        _emitted: &EmittedPackage,
    ) {
    }
}

#[tokio::test]
async fn cross_package_bmeta_bcu_cleanup_works_end_to_end() {
    const LIB_SRC: &str = r#"
class LibResource {
    log: baml.sync.Mutex<string[]>,
    tag: string,

    implements baml.Cleanup {
        function cleanup(self) -> void throws never {
            self.log.with((mut l) -> void throws never {
                l.push(`lib:${self.tag}`);
            });
        }
    }
}

class LibPlain {
    x: int,
}

function make_resource(log: baml.sync.Mutex<string[]>, tag: string) -> LibResource throws never {
    LibResource { log: log.clone(), tag: tag }
}
"#;

    // 1. Compile upstream `lib` independently and serialize `.bmeta` + `EmittedPackage`.
    let (meta_blob, emitted_lib) = {
        let mut db = ProjectDatabase::new();
        db.workspace(Path::new("/cross-pkg-cleanup-lib"));
        db.dependency("lib");
        db.file("<builtin>/lib/lib.baml", LIB_SRC);
        assert_no_diagnostic_errors(&db);
        let lib = db.dependency_named("lib");
        let meta = export_interface(&db, lib);
        let blob = baml_artifact::encode(baml_artifact::ArtifactKind::PackageInterface, &meta)
            .expect("encode lib .bmeta");
        let round_trip = BcuMeta::decode_artifact(&blob).expect("decode lib .bmeta");
        assert_eq!(meta, round_trip, ".bmeta must round-trip cleanly");
        let emitted = emit_package(&db, lib, OptLevel::One).expect("emit lib");
        (blob, emitted)
    };

    // 2. Downstream `app` mounts `lib` strictly via `.bmeta`:
    //    - out-of-body `implement baml.Cleanup for lib.LibPlain` is rejected with E0126.
    //    - invalid signature inside `implements baml.Cleanup` is rejected with E0120.
    {
        let mut db = ProjectDatabase::new();
        db.workspace(Path::new("/cross-pkg-cleanup-app-bad"));
        db.mount("lib", meta_blob.clone());
        db.file(
            "main.baml",
            r#"
implement baml.Cleanup for lib.LibPlain {
    function cleanup(self) -> void throws never {}
}

class BadAppCleanup {
    implements baml.Cleanup {
        function cleanup(self, force: bool) -> string throws never { "nope" }
    }
}

function bad_cross_pkg_cleanup(r: lib.LibResource) -> void throws never {
    r.cleanup();
    let _f = r.cleanup;
    lib.LibResource.cleanup(r);
}
"#,
        );
        let diags = collect_diagnostics(&db);
        assert!(
            diags
                .iter()
                .any(|d| d.id == DiagnosticId::OutOfBodyImplementsInClassOnlyInterface),
            "expected E0126 for cross-package out-of-body baml.Cleanup impl, got:\n{diags:#?}"
        );
        assert!(
            diags
                .iter()
                .any(|d| d.id == DiagnosticId::InterfaceMethodSignatureMismatch),
            "expected E0120 for invalid baml.Cleanup signature, got:\n{diags:#?}"
        );
        let explicit_calls = diags
            .iter()
            .filter(|d| d.id == DiagnosticId::ExplicitCleanupCall)
            .count();
        assert_eq!(
            explicit_calls, 3,
            "expected 3 E0195 ExplicitCleanupCall diagnostics for cross-package calls/values, got:\n{diags:#?}"
        );
    }

    // 3. Downstream `app` mounts `lib` strictly via `.bmeta` + served package:
    //    GC finalization and reflection work across the package boundary.
    {
        let mut db = ProjectDatabase::new();
        db.workspace(Path::new("/cross-pkg-cleanup-app-ok"));
        db.mount("lib", meta_blob);
        db.file(
            "main.baml",
            r#"
function abandon_lib(log: baml.sync.Mutex<string[]>) -> void throws never {
    let _r = lib.make_resource(log, "gc");
}

function main() -> string throws never {
    // GC finalization on imported class.
    let init: string[] = [];
    let gc_log = baml.sync.Mutex.new(move init);
    abandon_lib(gc_log);
    baml.sys.collect_garbage();
    baml.sys.collect_garbage();

    // Reflection across package boundary.
    let cleanup_ty = reflect.Type.of<baml.Cleanup>();
    let res_impl = reflect.Type.of<lib.LibResource>().implements(cleanup_ty);
    let plain_impl = reflect.Type.of<lib.LibPlain>().implements(cleanup_ty);

    let joined = gc_log.with((mut l) -> string throws never { l.join(",") });
    `${joined}|${res_impl}:${plain_impl}`
}
"#,
        );
        assert_no_diagnostic_errors(&db);
        let root = db.workspace_root().expect("workspace root");
        let served = ServedLib {
            root: db.dependency_named("lib"),
            emitted: emitted_lib,
        };
        let program = CheckedWorld::collect(&db, root)
            .expect("app checks clean")
            .compile_with(OptLevel::One, &served)
            .expect("app links against served lib");
        let out = run_compiled(program, "main", IndexMap::new(), false).await;
        assert_eq!(
            out.result,
            Ok(BexExternalValue::String("lib:gc|true:false".into()))
        );
    }
}

// ============================================================================
// 5. `rust class` Cannot Implement `baml.Cleanup` Directly (E0196)
// ============================================================================

#[test]
fn rust_class_cannot_implement_cleanup_directly() {
    // Directly implementing `baml.Cleanup` on a `rust class` is rejected with E0196.
    let errs = error_diagnostics_for(
        r#"
rust class Foo {
    implements baml.Cleanup {
        function cleanup(self) -> void throws never {}
    }
}
"#,
    );
    assert!(
        errs.iter()
            .any(|d| d.id == DiagnosticId::RustClassImplementsCleanup),
        "expected E0196 RustClassImplementsCleanup, got:\n{errs:#?}"
    );
    let diag = errs
        .iter()
        .find(|d| d.id == DiagnosticId::RustClassImplementsCleanup)
        .expect("E0196 diagnostic present");
    assert_eq!(diag.id.code(), "E0196");
    assert!(
        diag.message
            .contains("rust class `Foo` cannot implement `baml.Cleanup`"),
        "unexpected E0196 message: {}",
        diag.message
    );

    // Out-of-body `implement baml.Cleanup for Foo` is already rejected with E0126.
    assert_has_code(
        r#"
rust class Foo {}
implement baml.Cleanup for Foo {
    function cleanup(self) -> void throws never {}
}
"#,
        DiagnosticId::OutOfBodyImplementsInClassOnlyInterface,
    );

    // Wrapping a `rust class` in an ordinary `class` that implements `baml.Cleanup` compiles cleanly.
    assert_clean(
        r#"
rust class Foo {
    rust function close(self) -> void throws never
}

class Wrapper {
    inner: Foo,
    implements baml.Cleanup {
        function cleanup(self) -> void throws never {
            self.inner.close();
        }
    }
}
"#,
    );
}
