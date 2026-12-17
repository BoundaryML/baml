//! Cross-package and host-boundary validation for `baml.panics.Panic` and
//! `//baml:in_class_only`.
//!
//! Covers:
//! - Layer 2: Cross-package `.bmeta` / `.bcu` enforcement & runtime behavior across
//!   a mounted dependency boundary.
//! - Layer 3: `EngineError::UnhandledThrow { is_panic }` at the host boundary.
//!
//! Single-package declaration checks live in `projects/diagnostic_errors/panic_interface_*`,
//! `projects/broken_syntax/panic_interface_*` and
//! `baml_src/panic_channel/panic_declarations.baml`. Runtime catch semantics and
//! reflection for user panic classes live in `baml_src/panic_channel/`.

use std::{path::Path, sync::Arc};

use baml_compiler_diagnostics::DiagnosticId;
use baml_compiler2_emit::{OptLevel, emit_package};
use baml_compiler2_hir_ty::package_interface::{BcuMeta, export_interface};
use baml_db::{
    CheckedWorld, EmittedPackage, PackageCache, ProjectDatabase, collect_diagnostics,
    testing::assert_no_diagnostic_errors,
};
use baml_tests::engine::{TestDbExt, compile_source_with_opt, run_compiled};
use bex_engine::{BexEngine, BexExternalValue, EngineError, FunctionCallContextBuilder};
use indexmap::IndexMap;
use sys_native::SysOpsExt;

// ============================================================================
// Layer 2: Cross-Package `.bmeta` / `.bcu` Enforcement & Runtime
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
async fn cross_package_bmeta_bcu_panic_and_in_class_only() {
    const LIB_SRC: &str = r#"
class LibPanic {
    code: int,
    implements baml.panics.Panic {}
}

class LibError {
    msg: string,
}

//baml:in_class_only
interface LibMarker {}

function trigger_lib_panic(code: int) -> int throws never {
    throw LibPanic { code: code };
}
"#;

    // 1. Compile `lib` independently and serialize `.bmeta` + `EmittedPackage`.
    let (meta_blob, emitted_lib) = {
        let mut db = ProjectDatabase::new();
        db.workspace(Path::new("/cross-pkg-lib"));
        db.dependency("lib");
        db.file("<builtin>/lib/lib.baml", LIB_SRC);
        assert_no_diagnostic_errors(&db);
        let lib = db.dependency_named("lib");
        let meta = export_interface(&db, lib);
        let blob = baml_artifact::encode(baml_artifact::ArtifactKind::PackageInterface, &meta)
            .expect("encode lib .bmeta");
        let round_trip = BcuMeta::decode_artifact(&blob).expect("decode lib .bmeta");
        assert_eq!(
            meta, round_trip,
            ".bmeta must round-trip with is_panic & in_class_only"
        );
        let emitted = emit_package(&db, lib, OptLevel::One).expect("emit lib");
        (blob, emitted)
    };

    // 2. Downstream `app` mounts `lib` strictly via `.bmeta`:
    //    rejects out-of-body `implement baml.panics.Panic for lib.LibError`
    //    and out-of-body `implement lib.LibMarker for AppClass`.
    {
        let mut db = ProjectDatabase::new();
        db.workspace(Path::new("/cross-pkg-app-bad"));
        db.mount("lib", meta_blob.clone());
        db.file(
            "main.baml",
            r#"
class AppClass { x: int }
implement baml.panics.Panic for lib.LibError {}
implement lib.LibMarker for AppClass {}
"#,
        );
        let diags = collect_diagnostics(&db);
        let e0126_count = diags
            .iter()
            .filter(|d| d.id == DiagnosticId::OutOfBodyImplementsInClassOnlyInterface)
            .count();
        assert_eq!(
            e0126_count, 2,
            "expected 2 E0126 errors across mounted `.bmeta` boundary, got:\n{diags:#?}"
        );
    }

    // 3. Downstream `app` mounts `lib` strictly via `.bmeta` + served package:
    //    - throwing `lib.LibPanic` in `throws never` compiles;
    //    - `catch (e) { _ => ... }` does NOT catch `lib.LibPanic`;
    //    - `catch (e) { baml.panics.Panic => ... }` DOES catch `lib.LibPanic`.
    {
        let mut db = ProjectDatabase::new();
        db.workspace(Path::new("/cross-pkg-app-ok"));
        db.mount("lib", meta_blob);
        db.file(
            "main.baml",
            r#"
function throw_imported_panic() -> int throws never {
    throw lib.LibPanic { code: 77 };
}

function main() -> string throws never {
    let skipped = {
        {
            throw_imported_panic()
        } catch (e) {
            _ => -1
        }
    } catch (p) {
        let lp: lib.LibPanic => lp.code
    };

    let caught_via_iface = {
        lib.trigger_lib_panic(99)
    } catch (e) {
        baml.panics.Panic => 99
    };

    `${skipped}:${caught_via_iface}`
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
        assert_eq!(out.result, Ok(BexExternalValue::String("77:99".into())));
    }
}

// ============================================================================
// Layer 3: Engine `UnhandledThrow.is_panic`
// ============================================================================

#[tokio::test]
async fn engine_unhandled_throw_sets_is_panic_flag() {
    let source = r#"
class MyPanic {
    code: int,
    implements baml.panics.Panic {}
}

class MyError {
    code: int,
}

function raise_user_panic() -> int throws never {
    throw MyPanic { code: 500 };
}

function raise_user_error() -> int throws MyError {
    throw MyError { code: 400 };
}
"#;
    let program = compile_source_with_opt(source, OptLevel::One);
    let engine = Arc::new(
        BexEngine::new(program, Arc::new(sys_ops::SysOps::native()), Vec::new()).expect("engine"),
    );

    let panic_res = engine
        .call_function_bound_args(
            "user.raise_user_panic",
            Vec::new(),
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await;
    match panic_res {
        Err(EngineError::UnhandledThrow {
            value, is_panic, ..
        }) => {
            assert!(
                is_panic,
                "user panic must set UnhandledThrow.is_panic = true"
            );
            assert!(
                matches!(
                    value.as_ref(),
                    BexExternalValue::Instance { class_name, .. } if class_name == "user.MyPanic"
                ),
                "unexpected value: {value:?}"
            );
        }
        other => panic!("expected UnhandledThrow for MyPanic, got: {other:?}"),
    }

    let err_res = engine
        .call_function_bound_args(
            "user.raise_user_error",
            Vec::new(),
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await;
    match err_res {
        Err(EngineError::UnhandledThrow {
            value, is_panic, ..
        }) => {
            assert!(
                !is_panic,
                "regular error must set UnhandledThrow.is_panic = false"
            );
            assert!(
                matches!(
                    value.as_ref(),
                    BexExternalValue::Instance { class_name, .. } if class_name == "user.MyError"
                ),
                "unexpected value: {value:?}"
            );
        }
        other => panic!("expected UnhandledThrow for MyError, got: {other:?}"),
    }
}
