//! End-to-end validation suite for `baml.panics.Panic` and `//baml:in_class_only`.
//!
//! Covers:
//! - Layer 1: Parser directive checks, `//baml:in_class_only` enforcement (E0126),
//!   `requires baml.panics.Panic`, throws inference, E0097 on body-bearing and
//!   bodyless (`interface` required methods) signatures, generic `T extends baml.panics.Panic`,
//!   generic panic classes, and `catch_all_panics` exhaustiveness (E0062).
//! - Layer 2: Cross-package `.bmeta` / `.bcu` enforcement & runtime behavior across
//!   a mounted dependency boundary.
//! - Layer 3: `EngineError::UnhandledThrow { is_panic }` at the host boundary.
//!
//! Runtime catch semantics and reflection for user panic classes live in
//! `baml_src/panic_channel/`.

use std::{path::Path, sync::Arc};

use baml_compiler_diagnostics::{Diagnostic, DiagnosticId, Severity};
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

fn diagnostics_for(source: &str) -> Vec<Diagnostic> {
    let mut db = ProjectDatabase::new();
    db.workspace(Path::new("/panic-interface-test"));
    db.file("main.baml", source);
    collect_diagnostics(&db)
        .into_iter()
        .filter(|d| d.severity == Severity::Error || d.id == DiagnosticId::ThrowsContractExtraneous)
        .collect()
}

fn error_diagnostics_for(source: &str) -> Vec<Diagnostic> {
    let mut db = ProjectDatabase::new();
    db.workspace(Path::new("/panic-interface-test"));
    db.file("main.baml", source);
    collect_diagnostics(&db)
        .into_iter()
        .filter(|d| d.severity == Severity::Error)
        .collect()
}

fn assert_clean(source: &str) {
    let diags = diagnostics_for(source);
    assert!(
        diags.is_empty(),
        "expected no diagnostics, got:\n{diags:#?}\nfor source:\n{source}"
    );
}

fn assert_has_code(source: &str, id: DiagnosticId) {
    let diags = diagnostics_for(source);
    assert!(
        diags.iter().any(|d| d.id == id),
        "expected diagnostic {id:?} ({}), got:\n{diags:#?}\nfor source:\n{source}",
        id.code()
    );
}

// ============================================================================
// Layer 1: Parser, Type Checker & Diagnostics
// ============================================================================

#[test]
fn in_class_only_directive_placement() {
    // Valid on interface.
    assert_clean(
        r#"
//baml:in_class_only
interface Redacted {}

class Secret {
    value: string,
    implements Redacted {}
}
"#,
    );

    // Rejected on class, function, enum.
    for (kind, src) in [
        ("class", "//baml:in_class_only\nclass A { x: int }"),
        (
            "function",
            "//baml:in_class_only\nfunction f() -> int { 1 }",
        ),
        ("enum", "//baml:in_class_only\nenum E { A }"),
    ] {
        let errs = error_diagnostics_for(src);
        assert!(
            errs.iter().any(|d| d
                .message
                .contains("can only be attached to interface definitions")),
            "expected interface-only directive error on {kind}, got:\n{errs:#?}"
        );
    }
}

#[test]
fn in_class_only_enforcement_same_file_and_targets() {
    // Valid: in-body `implements baml.panics.Panic {}`.
    assert_clean(
        r#"
class InvariantViolation {
    message: string,
    implements baml.panics.Panic {}
}
"#,
    );

    // Rejected: out-of-body `implement baml.panics.Panic for A {}`.
    assert_has_code(
        r#"
class A { x: int }
implement baml.panics.Panic for A {}
"#,
        DiagnosticId::OutOfBodyImplementsInClassOnlyInterface,
    );

    // Rejected: out-of-body user-defined `//baml:in_class_only` interface.
    assert_has_code(
        r#"
//baml:in_class_only
interface Redacted {}

class Secret { value: string }
implement Redacted for Secret {}
"#,
        DiagnosticId::OutOfBodyImplementsInClassOnlyInterface,
    );

    // Rejected: blanket impl `implement<T> baml.panics.Panic for T {}`.
    assert_has_code(
        r#"
implement<T> baml.panics.Panic for T {}
"#,
        DiagnosticId::OutOfBodyImplementsInClassOnlyInterface,
    );

    // Rejected: primitive impl `implement baml.panics.Panic for string {}`.
    assert_has_code(
        r#"
implement baml.panics.Panic for string {}
"#,
        DiagnosticId::OutOfBodyImplementsInClassOnlyInterface,
    );

    // Rejected: enum impl `implement baml.panics.Panic for E {}`.
    assert_has_code(
        r#"
enum E { A }
implement baml.panics.Panic for E {}
"#,
        DiagnosticId::OutOfBodyImplementsInClassOnlyInterface,
    );
}

#[test]
fn in_class_only_enforcement_same_package_other_file() {
    let mut db = ProjectDatabase::new();
    db.workspace(Path::new("/panic-same-pkg"));
    db.file(
        "types.baml",
        r#"
//baml:in_class_only
interface Marker {}

class Holder {
    x: int,
}
"#,
    );
    db.file(
        "bad_impl.baml",
        r#"
implement Marker for Holder {}
implement baml.panics.Panic for Holder {}
"#,
    );
    let diags = collect_diagnostics(&db);
    let e0126_count = diags
        .iter()
        .filter(|d| d.id == DiagnosticId::OutOfBodyImplementsInClassOnlyInterface)
        .count();
    assert_eq!(
        e0126_count, 2,
        "expected 2 E0126 diagnostics for cross-file out-of-body impls, got:\n{diags:#?}"
    );
}

#[test]
fn sub_interface_requiring_panic() {
    // Valid: in-body `Panic` + out-of-body `DomainPanic`.
    assert_clean(
        r#"
interface DomainPanic requires baml.panics.Panic {
    function code(self) -> int throws never;
}

class BadInput {
    detail: string,
    implements baml.panics.Panic {}
}

implement DomainPanic for BadInput {
    function code(self) -> int throws never { 400 }
}

function raise_domain<T extends DomainPanic>(p: T) -> never throws never {
    throw p;
}
"#,
    );

    // Rejected: missing in-body `Panic` when implementing `DomainPanic`.
    assert_has_code(
        r#"
interface DomainPanic requires baml.panics.Panic {
    function code(self) -> int throws never;
}

class NotAPanic {
    detail: string,
}

implement DomainPanic for NotAPanic {
    function code(self) -> int throws never { 400 }
}
"#,
        DiagnosticId::MissingRequiredInterface,
    );
}

#[test]
fn throws_inference_and_bodyless_panic_throws_rejection() {
    // Pure user panic throw -> `throws never` passes.
    // Mixed user panic + error -> infers `throws MyError`.
    // Generic `T extends baml.panics.Panic` -> `throws never`.
    // Generic panic class `BoxPanic<T>` -> `throws never`.
    assert_clean(
        r#"
class MyPanic {
    message: string,
    implements baml.panics.Panic {}
}

class BoxPanic<T> {
    value: T,
    implements baml.panics.Panic {}
}

class MyError {
    message: string,
}

function raise_panic() -> int throws never {
    throw MyPanic { message: "boom" };
}

function raise_box_panic() -> int throws never {
    throw BoxPanic<int> { value: 42 };
}

function raise_mixed(cond: bool) -> int throws MyError {
    if (cond) {
        throw MyPanic { message: "boom" };
    } else {
        throw MyError { message: "err" };
    }
}

function raise_generic<T extends baml.panics.Panic>(p: T) -> never throws never {
    throw p;
}
"#,
    );

    // Body-bearing function declaring `throws MyPanic` triggers E0097.
    assert_has_code(
        r#"
class MyPanic {
    message: string,
    implements baml.panics.Panic {}
}

function bad() -> int throws MyPanic {
    throw MyPanic { message: "boom" };
}
"#,
        DiagnosticId::ThrowsContractExtraneous,
    );

    // Bodyless interface required method declaring `throws MyPanic` triggers E0097.
    assert_has_code(
        r#"
class MyPanic {
    message: string,
    implements baml.panics.Panic {}
}

interface Runner {
    function run(self) -> int throws MyPanic;
}
"#,
        DiagnosticId::ThrowsContractExtraneous,
    );

    // Bodyless interface required method declaring `throws MyError | baml.panics.Panic` triggers E0097.
    assert_has_code(
        r#"
class MyError { message: string }

interface Runner {
    function run(self) -> int throws MyError | baml.panics.Panic;
}
"#,
        DiagnosticId::ThrowsContractExtraneous,
    );

    // `baml.errors.Panic` was moved to `baml.panics.Panic` cleanly (pre-1.0, no compat alias).
    let errs = error_diagnostics_for(
        r#"
function f(p: baml.errors.Panic) -> int {
    0
}
"#,
    );
    assert!(
        !errs.is_empty(),
        "expected `baml.errors.Panic` to be unresolved after move to `baml.panics.Panic`"
    );
}

#[test]
fn catch_all_panics_exhaustiveness_open_interface() {
    // Concrete panic classes alone never satisfy `catch_all_panics` (open interface) -> E0062 naming `baml.panics.Panic`.
    let errs = error_diagnostics_for(
        r#"
class MyPanic {
    message: string,
    implements baml.panics.Panic {}
}

class MyError {
    message: string,
}

function f() -> int throws MyError {
    throw MyError { message: "err" };
}

function caller() -> int {
    f() catch_all_panics (e) {
        MyError => 1,
        MyPanic => 2,
        baml.panics.DivisionByZero => 3,
    }
}
"#,
    );
    assert!(
        errs.iter()
            .any(|d| d.id == DiagnosticId::NonExhaustiveMatch
                && d.message.contains("baml.panics.Panic")),
        "expected E0062 reporting missing `baml.panics.Panic`, got:\n{errs:#?}"
    );

    // `catch_all_panics` with `baml.panics.Panic` or `_`, and `catch_all` with `_`, all pass.
    assert_clean(
        r#"
class MyPanic {
    message: string,
    implements baml.panics.Panic {}
}

class MyError {
    message: string,
}

function f() -> int throws MyError {
    throw MyError { message: "err" };
}

function via_interface() -> int throws never {
    f() catch_all_panics (e) {
        MyError => 1,
        let p: baml.panics.Panic => {
            let _ = p;
            2
        }
    }
}

function via_wildcard() -> int throws never {
    f() catch_all_panics (e) {
        _ => 0
    }
}

function via_catch_all() -> int throws never {
    f() catch_all (e) {
        _ => 0
    }
}

function rethrow_panic_from_catch_all_panics() -> int throws never {
    (1 / 0) catch_all_panics (e) {
        _ => throw e
    }
}
"#,
    );
}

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
