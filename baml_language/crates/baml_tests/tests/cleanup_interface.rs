//! End-to-end validation suite for `baml.Cleanup` (BEP-093 Part 3).
//!
//! Covers:
//! 1. In-body `implements baml.Cleanup { function cleanup(self) -> void throws never { ... } }`
//!    across explicit calls, double-call run-once guard, `defer`, GC finalization,
//!    generic classes, and unit-type return spellings (`void`, `null`, unit alias).
//! 2. `//baml:in_class_only` enforcement: out-of-body impls, blanket impls, non-class
//!    impls, and runtime `reflect` class-builder witnesses are rejected.
//! 3. Ordinary interface conformance rejects invalid `cleanup` signatures inside
//!    `implements baml.Cleanup` (missing method, extra param, wrong return type,
//!    defaulted `self`, throwing non-`never`, generic method params).
//! 4. Unrelated `cleanup` methods on classes NOT implementing `baml.Cleanup` (inherent
//!    methods and unrelated interfaces) compile cleanly with NO run-once latch and NO
//!    GC finalization; classes may even have BOTH an inherent `cleanup(...)` and
//!    `implements baml.Cleanup`.
//! 5. Generic bounds (`T extends baml.Cleanup`), dynamic `baml.Cleanup` dispatch, and
//!    reflection (`reflect.Type.implements`).
//! 6. Cross-package `.bmeta` / `.bcu` compilation, `in_class_only` enforcement,
//!    explicit/generic dispatch, reflection, and GC finalization.

use std::{path::Path, sync::Arc};

use baml_compiler_diagnostics::{Diagnostic, DiagnosticId, Severity};
use baml_compiler2_emit::{OptLevel, emit_package};
use baml_compiler2_hir_ty::package_interface::{BcuMeta, export_interface};
use baml_db::{
    CheckedWorld, EmittedPackage, PackageCache, ProjectDatabase, collect_diagnostics,
    testing::assert_no_diagnostic_errors,
};
use baml_tests::engine::{TestDbExt, compile_source_with_opt, run_compiled};
use bex_engine::{BexEngine, BexExternalValue, FunctionCallContextBuilder};
use indexmap::IndexMap;
use sys_native::SysOpsExt;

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
// 1. `//baml:in_class_only` Enforcement for `baml.Cleanup`
// ============================================================================

#[test]
fn in_class_only_rejects_out_of_body_blanket_and_non_class_impls() {
    // Out-of-body impl on a class.
    assert_has_code(
        r#"
class Res { x: int }
implement baml.Cleanup for Res {
    function cleanup(self) -> void throws never {}
}
"#,
        DiagnosticId::OutOfBodyImplementsInClassOnlyInterface,
    );

    // Blanket impl.
    assert_has_code(
        r#"
implement<T> baml.Cleanup for T {
    function cleanup(self) -> void throws never {}
}
"#,
        DiagnosticId::OutOfBodyImplementsInClassOnlyInterface,
    );

    // Non-class target (primitive).
    assert_has_code(
        r#"
implement baml.Cleanup for string {
    function cleanup(self) -> void throws never {}
}
"#,
        DiagnosticId::OutOfBodyImplementsInClassOnlyInterface,
    );
}

// ============================================================================
// 2. Ordinary Interface Conformance on `implements baml.Cleanup`
// ============================================================================

#[test]
fn invalid_signatures_inside_implements_cleanup_rejected_by_interface_conformance() {
    // Missing required `cleanup` method.
    assert_has_code(
        r#"
class Missing {
    x: int,
    implements baml.Cleanup {}
}
"#,
        DiagnosticId::MissingInterfaceMethod,
    );

    // Extra parameter.
    assert_has_code(
        r#"
class ExtraParam {
    x: int,
    implements baml.Cleanup {
        function cleanup(self, force: bool) -> void throws never {}
    }
}
"#,
        DiagnosticId::InterfaceMethodSignatureMismatch,
    );

    // Wrong return type.
    assert_has_code(
        r#"
class WrongReturn {
    x: int,
    implements baml.Cleanup {
        function cleanup(self) -> string throws never { "nope" }
    }
}
"#,
        DiagnosticId::InterfaceMethodSignatureMismatch,
    );

    // Defaulted `self` parameter.
    assert_has_code(
        r#"
class DefaultedSelf {
    x: int,
    implements baml.Cleanup {
        function cleanup(self = null) -> void throws never {}
    }
}
"#,
        DiagnosticId::InterfaceMethodSignatureMismatch,
    );

    // Throws non-`never`.
    assert_has_code(
        r#"
class MyErr { message: string }
class ThrowingCleanup {
    x: int,
    implements baml.Cleanup {
        function cleanup(self) -> void throws MyErr {
            throw MyErr { message: "boom" };
        }
    }
}
"#,
        DiagnosticId::InterfaceMethodSignatureMismatch,
    );

    // Generic method parameter on `cleanup`.
    assert_has_code(
        r#"
class GenericMethodCleanup {
    x: int,
    implements baml.Cleanup {
        function cleanup<T>(self) -> void throws never {}
    }
}
"#,
        DiagnosticId::InterfaceMethodSignatureMismatch,
    );

    // Valid unit-type spellings and omitted `throws` on non-throwing body.
    assert_clean(
        r#"
type UnitAlias = void

class ViaVoid {
    implements baml.Cleanup {
        function cleanup(self) -> void throws never {}
    }
}

class ViaOmittedThrows {
    implements baml.Cleanup {
        function cleanup(self) -> void {}
    }
}

class ViaNull {
    implements baml.Cleanup {
        function cleanup(self) -> null {}
    }
}

class ViaAlias {
    implements baml.Cleanup {
        function cleanup(self) -> UnitAlias {}
    }
}
"#,
    );
}

// ============================================================================
// 3. Unrelated `cleanup` Methods Have No Magic Semantics
// ============================================================================

#[tokio::test]
async fn unrelated_cleanup_methods_have_no_latch_and_no_gc_finalization() {
    let source = r#"
class ManualCleaner {
    count: int,

    function cleanup(self, force: bool) -> string {
        self.count = self.count + 1;
        if (force) { `forced:${self.count}` } else { `soft:${self.count}` }
    }
}

class BareCleanup {
    log: string[],

    function cleanup(self) -> void {
        self.log.push("bare");
    }
}

interface CustomCleaner {
    function cleanup(self) -> void throws never;
}

class CustomImpl {
    log: string[],

    implements CustomCleaner {
        function cleanup(self) -> void throws never {
            self.log.push("custom");
        }
    }
}

class BothInherentAndFinalizer {
    log: string[],

    function cleanup(self, force: bool) -> string {
        self.log.push(if (force) { "inherent:force" } else { "inherent:soft" });
        "ok"
    }

    implements baml.Cleanup {
        function cleanup(self) -> void throws never {
            self.log.push("finalizer");
        }
    }
}

function abandon_non_finalizers(log: string[]) -> void throws never {
    let _b = BareCleanup { log: log };
    let _c = CustomImpl { log: log };
}

function abandon_both(log: string[]) -> void throws never {
    let _both = BothInherentAndFinalizer { log: log };
}

function main() -> string throws never {
    // 1. Inherent `cleanup(self, force: bool) -> string` runs every time.
    let m = ManualCleaner { count: 0 };
    let r1 = m.cleanup(true);
    let r2 = m.cleanup(false);

    // 2. Bare `function cleanup(self) -> void` without `implements baml.Cleanup`
    //    has NO run-once latch and is still callable.
    let bare = BareCleanup { log: [] };
    bare.cleanup();
    bare.cleanup();

    // 3. Unrelated interface with `cleanup(self)` has NO run-once latch and is
    //    still callable.
    let custom = CustomImpl { log: [] };
    custom.cleanup();
    custom.cleanup();

    // 4. Neither `BareCleanup` nor `CustomImpl` is finalized by GC.
    let gc_non_fin: string[] = [];
    abandon_non_finalizers(gc_non_fin);
    baml.sys.collect_garbage();

    // 5. Class with BOTH inherent `cleanup(self, force)` and `implements baml.Cleanup`:
    //    inherent runs every time, and GC runs the `baml.Cleanup` finalizer once.
    let both = BothInherentAndFinalizer { log: [] };
    both.cleanup(true);
    both.cleanup(false);

    let gc_both: string[] = [];
    abandon_both(gc_both);
    baml.sys.collect_garbage();

    `${r1}|${r2}|bare=${bare.log.length()}|custom=${custom.log.length()}|gc_non=${gc_non_fin.length()}|both=${both.log.join(",")}|gc_both=${gc_both.join(",")}`
}
"#;
    assert_clean(source);
    let program = compile_source_with_opt(source, OptLevel::Two);
    let out = run_compiled(program, "main", IndexMap::new(), false).await;
    assert_eq!(
        out.result,
        Ok(BexExternalValue::String(
            "forced:1|soft:2|bare=2|custom=2|gc_non=0|both=inherent:force,inherent:soft|gc_both=finalizer"
                .into()
        ))
    );
}

// ============================================================================
// 4. Explicit `baml.Cleanup.cleanup` Ban (E0195) & GC Lifecycle
// ============================================================================

#[test]
fn explicit_cleanup_calls_and_method_values_are_compile_errors() {
    // Every dispatch form for `baml.Cleanup.cleanup` must emit E0195 — and no
    // unrelated errors. Inherent `Both.cleanup(true)` must remain allowed.
    let source = r#"
interface Tag {}
class Item { implements Tag {} }
class R {
    implements baml.Cleanup { function cleanup(self) -> void throws never {} }
}
class Holder { r: R }
class Both {
    function cleanup(self, force: bool) -> void {}
    implements baml.Cleanup { function cleanup(self) -> void throws never {} }
}
class SelfCleanup {
    implements baml.Cleanup {
        function cleanup(self) -> void throws never { self.cleanup(); }
    }
}
class Box<T extends Tag> {
    items: T[],
    implements baml.Cleanup {
        function cleanup(self) -> void throws never {}
    }
}

function f_direct(r: R) -> void { r.cleanup(); }
function f_optional(r: R?) -> void { r?.cleanup(); }
function f_defer(r: R) -> void { defer { r.cleanup(); } }
function f_bound_val(r: R) -> () -> void throws never { r.cleanup }
function f_nested_bound_val(h: Holder) -> () -> void throws never { h.r.cleanup }
function f_ufcs_call(r: R) -> void { R.cleanup(r); }
function f_ufcs_val() -> (R) -> void throws never { R.cleanup }
function f_iface_call(r: R) -> void { baml.Cleanup.cleanup(r); }
function f_iface_val() -> (R) -> void throws never { baml.Cleanup.cleanup }
function f_qual_call(r: R) -> void { (R as baml.Cleanup).cleanup(r); }
function f_qual_val() -> (R) -> void throws never { (R as baml.Cleanup).cleanup }
function f_generic_call<T extends baml.Cleanup>(x: T) -> void throws never { x.cleanup(); }
function f_generic_val<T extends baml.Cleanup>(x: T) -> () -> void throws never { x.cleanup }
function f_dyn_call(x: baml.Cleanup) -> void throws never { x.cleanup(); }
function f_dyn_val(x: baml.Cleanup) -> () -> void throws never { x.cleanup }
function f_both_qual(b: Both) -> void {
    b.cleanup(true);
    (Both as baml.Cleanup).cleanup(b);
}
function f_infer_var_generic() -> void {
    let b = Box { items: [] };
    b.cleanup();
    b.items.push(Item {});
}
"#;

    let diags = error_diagnostics_for(source);
    assert!(
        diags
            .iter()
            .all(|d| d.id == DiagnosticId::ExplicitCleanupCall),
        "expected only E0195 ExplicitCleanupCall diagnostics, got:\n{diags:#?}"
    );
    assert_eq!(
        diags.len(),
        18,
        "expected 18 E0195 ExplicitCleanupCall diagnostics (1 per banned form), got:\n{diags:#?}"
    );
}

#[tokio::test]
async fn cleanup_lifecycle_concrete_generic_and_gc() {
    let source = r#"
class FileRes {
    log: string[],
    name: string,

    implements baml.Cleanup {
        function cleanup(self) -> void throws never {
            self.log.push(`closed:${self.name}`);
        }
    }
}

class GenericRes<T> {
    log: string[],
    value: T,

    implements baml.Cleanup {
        function cleanup(self) -> void throws never {
            self.log.push(`generic:${self.value}`);
        }
    }
}

function abandon_all(log: string[]) -> void throws never {
    let _f = FileRes { log: log, name: "gc_file" };
    let _g = GenericRes<int> { log: log, value: 42 };
}

function main() -> string throws never {
    // GC finalization runs once for concrete and generic classes.
    let gc_log: string[] = [];
    abandon_all(gc_log);
    baml.sys.collect_garbage();
    baml.sys.collect_garbage();
    let has_gc_file = gc_log.includes("closed:gc_file");
    let has_gc_gen = gc_log.includes("generic:42");

    `gc_len=${gc_log.length()}|f=${has_gc_file}|g=${has_gc_gen}`
}
"#;
    assert_clean(source);
    let program = compile_source_with_opt(source, OptLevel::Two);
    let out = run_compiled(program, "main", IndexMap::new(), false).await;
    assert_eq!(
        out.result,
        Ok(BexExternalValue::String("gc_len=2|f=true|g=true".into()))
    );
}

// ============================================================================
// 5. Reflection (`Type.implements` and Witness Rejection)
// ============================================================================

#[tokio::test]
async fn reflection_implements_and_rejects_runtime_cleanup_witness() {
    let source = r#"
class MyRes {
    x: int,
    implements baml.Cleanup {
        function cleanup(self) -> void throws never {}
    }
}

class PlainClass {
    x: int,
}

class ManualCleaner {
    x: int,
    function cleanup(self, force: bool) -> string { "manual" }
}

interface SubCleanup requires baml.Cleanup {}

function check_implements() -> string throws never {
    let cleanup_ty = reflect.Type.of<baml.Cleanup>();
    let my_res = reflect.Type.of<MyRes>().implements(cleanup_ty);
    let plain = reflect.Type.of<PlainClass>().implements(cleanup_ty);
    let manual = reflect.Type.of<ManualCleaner>().implements(cleanup_ty);
    let subproc = reflect.Type.of<baml.sys.Subprocess>().implements(cleanup_ty);
    let stream = reflect.Type.of<ai.stream.Stream<string>>().implements(cleanup_ty);
    `${my_res}:${plain}:${manual}:${subproc}:${stream}`
}

function reject_cleanup_witness() -> string throws never {
    {
        let _ = reflect.Interface.implementation<baml.Cleanup>();
        "unexpected_ok"
    } catch (e) {
        let err: reflect.errors.CompilationError => err.message
    }
}

function reject_sub_cleanup_extends() -> string throws never {
    {
        let _ = reflect.Class.extends<SubCleanup>("DynamicCleanup", {});
        "unexpected_ok"
    } catch (e) {
        let err: reflect.errors.CompilationError => err.message
    }
}
"#;
    let program = compile_source_with_opt(source, OptLevel::One);
    let engine = Arc::new(
        BexEngine::new(program, Arc::new(sys_ops::SysOps::native()), Vec::new()).expect("engine"),
    );

    let call = |name: &'static str| {
        let engine = Arc::clone(&engine);
        async move {
            engine
                .call_function_bound_args(
                    name,
                    Vec::new(),
                    FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
                    true,
                )
                .await
        }
    };

    assert_eq!(
        call("user.check_implements").await,
        Ok(BexExternalValue::String(
            "true:false:false:true:true".into()
        ))
    );

    for fn_name in [
        "user.reject_cleanup_witness",
        "user.reject_sub_cleanup_extends",
    ] {
        match call(fn_name).await {
            Ok(BexExternalValue::String(msg)) => {
                assert!(
                    msg.contains("in_class_only"),
                    "{fn_name}: expected in_class_only rejection message, got: {msg}"
                );
            }
            other => panic!("{fn_name}: expected CompilationError message, got: {other:?}"),
        }
    }
}

// ============================================================================
// 6. Cross-Package `.bmeta` / `.bcu` End-to-End Validation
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
    log: string[],
    tag: string,

    implements baml.Cleanup {
        function cleanup(self) -> void throws never {
            self.log.push(`lib:${self.tag}`);
        }
    }
}

class LibPlain {
    x: int,
}

function make_resource(log: string[], tag: string) -> LibResource throws never {
    LibResource { log: log, tag: tag }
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
function abandon_lib(log: string[]) -> void throws never {
    let _r = lib.make_resource(log, "gc");
}

function main() -> string throws never {
    // GC finalization on imported class.
    let gc_log: string[] = [];
    abandon_lib(gc_log);
    baml.sys.collect_garbage();
    baml.sys.collect_garbage();

    // Reflection across package boundary.
    let cleanup_ty = reflect.Type.of<baml.Cleanup>();
    let res_impl = reflect.Type.of<lib.LibResource>().implements(cleanup_ty);
    let plain_impl = reflect.Type.of<lib.LibPlain>().implements(cleanup_ty);

    `${gc_log.join(",")}|${res_impl}:${plain_impl}`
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
// 7. `rust class` Cannot Implement `baml.Cleanup` Directly (E0196)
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
