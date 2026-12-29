//! Comprehensive compiler, diagnostic, formatter, IDE (`baml describe`),
//! `.bmeta` (`InlineMirSection` determinism & slot omission), and `baml_bcu::validate`
//! tests for BEP-105 (`inline function` + `__FILE__`/`__LINE__`/`__COLUMN__`/`__FUNCTION__`/`__PACKAGE_NAME__`).

use std::path::Path;

use baml_base::{Name, SourceRootKind};
use baml_bcu::{
    BcuModuleTables, BcuValidationError, COMPILER_VERSION, FuncKey, LocalFunc, SymbolTable,
    mir::{
        BasicBlock, BlockId, Local, LocalDecl, MirFunction, MirFunctionBody, MirFunctionKind,
        OptLevel, Place, RuntimeTy, Rvalue, SiteToken, Statement, StatementKind, Terminator,
    },
};
use baml_compiler_diagnostics::{Diagnostic, DiagnosticId, Severity};
use baml_compiler2_hir_ty::package_interface::export_interface;
use baml_db::{ProjectDatabase, SourceRootSpec, collect_diagnostics};
use baml_tests::engine::TestDbExt;

fn error_diagnostics(db: &ProjectDatabase) -> Vec<Diagnostic> {
    collect_diagnostics(db)
        .into_iter()
        .filter(|d| d.severity == Severity::Error)
        .collect()
}

fn single_pkg_errors(source: &str) -> Vec<Diagnostic> {
    let mut db = ProjectDatabase::new();
    db.workspace(Path::new("/bep-105-single"));
    db.file("main.baml", source);
    error_diagnostics(&db)
}

fn assert_has_code(errs: &[Diagnostic], id: DiagnosticId) {
    assert!(
        errs.iter().any(|d| d.id == id),
        "expected diagnostic {:?} ({}), got:\n{errs:#?}",
        id,
        id.code(),
    );
}

fn assert_clean(db: &ProjectDatabase) {
    let errs = error_diagnostics(db);
    assert!(
        errs.is_empty(),
        "expected zero error diagnostics, got:\n{errs:#?}"
    );
}

// ============================================================================
// 1. Forbidden `inline` targets (E0200)
// ============================================================================

#[test]
fn e0200_forbids_inline_on_interface_required_and_default_methods() {
    let errs = single_pkg_errors(
        r#"
interface Greeter {
    inline function req(self) -> string throws never;
    inline function def(self) -> string throws never { "hi" }
}
"#,
    );
    let e0200: Vec<_> = errs
        .iter()
        .filter(|d| d.id == DiagnosticId::InvalidInlineTarget)
        .collect();
    assert_eq!(
        e0200.len(),
        2,
        "expected 2 E0200 diagnostics, got {errs:#?}"
    );
}

#[test]
fn e0200_forbids_inline_on_implements_and_default_implements_methods() {
    let errs = single_pkg_errors(
        r#"
interface I {
    function m(self) -> int throws never;
}
class C {
    x: int,
    implements I {
        inline function m(self) -> int throws never { self.x }
    }
}
interface J {
    function n(self) -> int throws never;
}
default implements<T> J for T {
    inline function n(self) -> int throws never { 1 }
}
"#,
    );
    let e0200: Vec<_> = errs
        .iter()
        .filter(|d| d.id == DiagnosticId::InvalidInlineTarget)
        .collect();
    assert_eq!(
        e0200.len(),
        2,
        "expected 2 E0200 diagnostics, got {errs:#?}"
    );
}

#[test]
fn e0200_forbids_inline_on_rust_and_builtin_functions() {
    let errs = single_pkg_errors(
        r#"
inline rust function r() -> int throws never
inline builtin function b() -> int throws never
"#,
    );
    let e0200: Vec<_> = errs
        .iter()
        .filter(|d| d.id == DiagnosticId::InvalidInlineTarget)
        .collect();
    assert_eq!(
        e0200.len(),
        2,
        "expected 2 E0200 diagnostics, got {errs:#?}"
    );
}

#[test]
fn e0200_forbids_inline_on_llm_function() {
    let errs = single_pkg_errors(
        r#"
inline function ask(q: string) -> string {
    client: "openai/gpt-4o",
    prompt: `Answer ${q}`,
}
"#,
    );
    assert_has_code(&errs, DiagnosticId::InvalidInlineTarget);
}

#[test]
fn e0200_forbids_inline_on_trace_hooked_function() {
    let errs = single_pkg_errors(
        r#"
function my_hook(ctx: baml.trace.Context, next: () -> int throws never) -> int throws never {
    next()
}
/// baml:$trace=root.my_hook
inline function hooked() -> int throws never { 42 }
"#,
    );
    assert_has_code(&errs, DiagnosticId::InvalidInlineTarget);
}

// ============================================================================
// 2. Recursion detection (E0201)
// ============================================================================

#[test]
fn e0201_rejects_direct_inline_recursion() {
    let errs = single_pkg_errors(
        r#"
inline function rec(n: int) -> int throws never {
    if (n <= 0) { 0 } else { rec(n - 1) }
}
"#,
    );
    assert_has_code(&errs, DiagnosticId::RecursiveInlineFunction);
    assert!(
        errs.iter().any(|d| d.message.contains("rec -> rec")),
        "expected cycle name `rec -> rec`, got:\n{errs:#?}"
    );
}

#[test]
fn e0201_rejects_mutual_inline_recursion() {
    let errs = single_pkg_errors(
        r#"
inline function a(n: int) -> int throws never {
    if (n <= 0) { 0 } else { b(n - 1) }
}
inline function b(n: int) -> int throws never {
    if (n <= 0) { 0 } else { a(n - 1) }
}
"#,
    );
    assert_has_code(&errs, DiagnosticId::RecursiveInlineFunction);
    assert!(
        errs.iter()
            .any(|d| d.message.contains("a -> b -> a") || d.message.contains("b -> a -> b")),
        "expected mutual cycle name, got:\n{errs:#?}"
    );
}

#[test]
fn e0201_rejects_inline_recursion_via_default_param_and_lambda() {
    let errs_default = single_pkg_errors(
        r#"
inline function d(x: int = d(1)) -> int throws never { x }
"#,
    );
    assert_has_code(&errs_default, DiagnosticId::RecursiveInlineFunction);

    let errs_lambda = single_pkg_errors(
        r#"
inline function l() -> () -> int throws never {
    () -> int { l()() }
}
"#,
    );
    assert_has_code(&errs_lambda, DiagnosticId::RecursiveInlineFunction);
}

#[test]
fn inline_calling_regular_recursive_helper_is_allowed() {
    let mut db = ProjectDatabase::new();
    db.workspace(Path::new("/bep-105-regular-rec"));
    db.file(
        "main.baml",
        r#"
function fact(n: int) -> int throws never {
    if (n <= 1) { 1 } else { n * fact(n - 1) }
}
inline function fast_fact(n: int) -> int throws never {
    fact(n)
}
"#,
    );
    assert_clean(&db);
}

// ============================================================================
// 3. Value capture rules (E0202) & closure hint synthesis
// ============================================================================

#[test]
fn e0202_rejects_call_site_sensitive_bare_captures_with_closure_hint() {
    let errs = single_pkg_errors(
        r#"
class Logger {
    inline function info(self, msg: string) -> string throws never {
        `${__FILE__}:${__LINE__}:${msg}`
    }
}

inline function audit(msg: string) -> string throws never {
    `${__FUNCTION__}:${msg}`
}

function test_captures(logger: Logger, items: string[]) -> void {
    let f1 = log.info;
    let f2 = reflect.Package.current;
    let f3 = items.map(audit);
    let f4 = logger.info;
    let f5 = assert.is_type<int>;
    let _ = (f1, f2, f3, f4, f5);
}
"#,
    );
    let e0202: Vec<_> = errs
        .iter()
        .filter(|d| d.id == DiagnosticId::CallSiteInlineFunctionValue)
        .collect();
    assert_eq!(
        e0202.len(),
        5,
        "expected 5 E0202 diagnostics, got:\n{errs:#?}"
    );
    assert!(
        e0202
            .iter()
            .any(|d| d.message.contains("(data) -> { log.info(data) }")),
        "expected log.info closure hint, got:\n{e0202:#?}"
    );
    assert!(
        e0202
            .iter()
            .any(|d| d.message.contains("() -> { reflect.Package.current() }")),
        "expected reflect.Package.current closure hint, got:\n{e0202:#?}"
    );
    assert!(
        e0202
            .iter()
            .any(|d| d.message.contains("(msg) -> { audit(msg) }")),
        "expected audit closure hint, got:\n{e0202:#?}"
    );
    assert!(
        e0202
            .iter()
            .any(|d| d.message.contains("(msg) -> { logger.info(msg) }")),
        "expected bound method closure hint skipping self, got:\n{e0202:#?}"
    );
}

#[test]
fn ordinary_inline_function_value_capture_is_allowed() {
    let mut db = ProjectDatabase::new();
    db.workspace(Path::new("/bep-105-ordinary-capture"));
    db.file(
        "main.baml",
        r#"
inline function clamp(x: int, lo: int, hi: int) -> int throws never {
    if (x < lo) { lo } else if (x > hi) { hi } else { x }
}
inline function double_it(x: int) -> int throws never { x * 2 }
function run(xs: int[]) -> int[] throws never {
    let f = clamp;
    let _ = f(5, 0, 10);
    xs.map(double_it)
}
"#,
    );
    assert_clean(&db);
}

// ============================================================================
// 4. Contextual keyword `inline` & private `log._emit` enforcement
// ============================================================================

#[test]
fn contextual_inline_usable_as_identifier_field_param_and_shorthand() {
    let mut db = ProjectDatabase::new();
    db.workspace(Path::new("/bep-105-contextual"));
    db.file(
        "main.baml",
        r#"
class Env {
    inline: int,
}
function check(inline: int) -> int throws never {
    let e = Env { inline };
    let v = e.inline;
    v + inline
}
"#,
    );
    assert_clean(&db);
}

#[test]
fn internal_log_emit_is_not_directly_callable_by_user_code() {
    let errs = single_pkg_errors(
        r#"
function bad() -> void throws never {
    log._emit(2, "hi", null, "main.baml", 1, 1, "bad", __PACKAGE_NAME__)
}
"#,
    );
    assert!(
        !errs.is_empty(),
        "expected compile error when calling internal `log._emit` directly"
    );
}

#[test]
fn formatter_preserves_inline_function_and_site_tokens_idempotently() {
    let src = r#"inline function trace_here(msg: string, line: int = __LINE__) -> string throws never {
    `${__FILE__}:${line}:${__COLUMN__}:${__FUNCTION__}:${msg}`
}

class Helper {
    inline function pkg_name(self) -> string throws never {
        __PACKAGE_NAME__
    }
}
"#;
    let opts = baml_fmt::FormatOptions::default();
    let formatted1 = baml_fmt::format(src, &opts).expect("first format succeeds");
    assert!(
        formatted1.contains("inline function trace_here("),
        "formatted output should preserve `inline function`: {formatted1}"
    );
    assert!(
        formatted1.contains("__FILE__")
            && formatted1.contains("__LINE__")
            && formatted1.contains("__COLUMN__")
            && formatted1.contains("__FUNCTION__")
            && formatted1.contains("__PACKAGE_NAME__"),
        "formatted output should preserve all 5 site tokens: {formatted1}"
    );
    let formatted2 = baml_fmt::format(&formatted1, &opts).expect("second format succeeds");
    assert_eq!(formatted1, formatted2, "baml_fmt must be idempotent");
}

// ============================================================================
// 6. `.bmeta` (`InlineMirSection`) determinism & slot omission + `validate`
// ============================================================================

#[test]
fn bmeta_inline_mir_is_deterministic_and_omits_call_site_bcu_slots() {
    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();
    let dir = Path::new("/pkgs/inlinelib");
    let lib = db
        .add_source_root(
            SourceRootSpec::new(dir, SourceRootKind::Dependency).named(Name::new("inlinelib")),
        )
        .expect("add lib");
    db.add_or_update_file_in(
        lib,
        &dir.join("lib.baml"),
        r#"
inline function ordinary_add(a: int, b: int) -> int throws never {
    a + b
}
inline function site_line() -> int throws never {
    __LINE__
}
function regular_fn() -> int throws never {
    ordinary_add(1, 2) + site_line()
}
"#,
    )
    .expect("add lib.baml");
    assert_clean(&db);

    let meta = export_interface(&db, lib);
    assert_eq!(
        meta.inline_mir.bodies.len(),
        2,
        "both exported inline functions should be in BcuMeta::inline_mir"
    );
    assert_eq!(
        meta.payload_digest(),
        meta.clone().in_deterministic_form().payload_digest(),
        "BcuMeta with InlineMirSection must be deterministic"
    );

    let ordinary_meta = meta
        .rows
        .functions
        .get(&vec![])
        .and_then(|ns| ns.get(&Name::new("ordinary_add")))
        .and_then(|f| f.inline)
        .expect("ordinary_add exported as inline");
    assert!(!ordinary_meta.uses_call_site);

    let site_meta = meta
        .rows
        .functions
        .get(&vec![])
        .and_then(|ns| ns.get(&Name::new("site_line")))
        .and_then(|f| f.inline)
        .expect("site_line exported as inline");
    assert!(site_meta.uses_call_site);

    // Check finalized `.bcu`: `ordinary_add` keeps a LocalFunc slot, `site_line` does NOT!
    let bcu = baml_compiler2_mir::lower_package(&db, lib, OptLevel::Zero)
        .as_ref()
        .expect("lower lib");
    let has_slot = |name: &str| {
        bcu.funcs.locals().iter().any(|lf| match &lf.key {
            FuncKey::Free(wire) => wire.name().as_str() == name,
            _ => false,
        })
    };
    assert!(
        has_slot("ordinary_add"),
        "ordinary inline function must retain a .bcu slot"
    );
    assert!(
        !has_slot("site_line"),
        "call-site-sensitive inline function must NOT emit a .bcu slot"
    );
    assert!(has_slot("regular_fn"));
}

#[test]
fn bcu_validate_rejects_unresolved_rvalue_site() {
    let mut funcs = SymbolTable::new();
    funcs.push_local(LocalFunc {
        key: FuncKey::Free(baml_type::WireName::own(Vec::new(), Name::new("bad"))),
        file: None,
        body: MirFunction {
            arity: 0,
            span: None,
            kind: MirFunctionKind::Bytecode(MirFunctionBody {
                blocks: vec![BasicBlock {
                    id: BlockId(0),
                    statements: vec![Statement {
                        kind: StatementKind::Assign {
                            destination: Place::Local(Local(0)),
                            value: Rvalue::Site(SiteToken::Line),
                        },
                        span: None,
                    }],
                    terminator: Some(Terminator::Return),
                    span: None,
                    terminator_span: None,
                    unwind: None,
                    handling: None,
                    landing: None,
                    shielded: false,
                    inline: None,
                }],
                entry: BlockId(0),
                locals: vec![LocalDecl {
                    name: None,
                    ty: RuntimeTy::Int,
                    span: None,
                    scope_span: None,
                    is_captured: false,
                    maybe_omitted: false,
                    checked_unknown: false,
                }],
                captures: Vec::new(),
            }),
            lambdas: Vec::new(),
            synthetic: None,
            scoped_type_params: Vec::new(),
            layout: baml_type::CallLayout::default(),
            signature: None,
            origin: baml_bcu::mir::FunctionOrigin::UserDefined,
            body_meta: None,
            trace_passthrough: false,
            has_trace_hook: false,
            inline_scopes: Vec::new(),
        },
    });
    let tables = BcuModuleTables {
        meta_digest: Default::default(),
        compiler_version: COMPILER_VERSION.to_owned(),
        claimed_version: None,
        dependencies: Default::default(),
        files: Vec::new(),
        file_line_starts: Vec::new(),
        foreign_file_owners: Vec::new(),
        type_defs: SymbolTable::new(),
        globals: SymbolTable::new(),
        funcs,
        impl_rules: Vec::new(),
        global_init_order: Vec::new(),
        init_func: None,
        test_init: None,
        well_known_types: Vec::new(),
    };
    let err = tables
        .validate(false)
        .expect_err("finalized .bcu containing Rvalue::Site must be rejected");
    assert!(
        matches!(
            err,
            BcuValidationError::UnresolvedSiteToken {
                token: SiteToken::Line,
                ..
            }
        ),
        "expected UnresolvedSiteToken(Line), got {err:?}"
    );
}

#[test]
fn bcu_validate_rejects_out_of_bounds_package_const() {
    let mut funcs = SymbolTable::new();
    funcs.push_local(LocalFunc {
        key: FuncKey::Free(baml_type::WireName::own(Vec::new(), Name::new("bad_pkg"))),
        file: None,
        body: MirFunction {
            arity: 0,
            span: None,
            kind: MirFunctionKind::Bytecode(MirFunctionBody {
                blocks: vec![BasicBlock {
                    id: BlockId(0),
                    statements: vec![Statement {
                        kind: StatementKind::Assign {
                            destination: Place::Local(Local(0)),
                            value: Rvalue::PackageConst(baml_type::wire::DepSlot(99)),
                        },
                        span: None,
                    }],
                    terminator: Some(Terminator::Return),
                    span: None,
                    terminator_span: None,
                    unwind: None,
                    handling: None,
                    landing: None,
                    shielded: false,
                    inline: None,
                }],
                entry: BlockId(0),
                locals: vec![LocalDecl {
                    name: None,
                    ty: RuntimeTy::Unknown,
                    span: None,
                    scope_span: None,
                    is_captured: false,
                    maybe_omitted: false,
                    checked_unknown: false,
                }],
                captures: Vec::new(),
            }),
            lambdas: Vec::new(),
            synthetic: None,
            scoped_type_params: Vec::new(),
            layout: baml_type::CallLayout::default(),
            signature: None,
            origin: baml_bcu::mir::FunctionOrigin::UserDefined,
            body_meta: None,
            trace_passthrough: false,
            has_trace_hook: false,
            inline_scopes: Vec::new(),
        },
    });
    let tables = BcuModuleTables {
        meta_digest: Default::default(),
        compiler_version: COMPILER_VERSION.to_owned(),
        claimed_version: None,
        dependencies: Default::default(),
        files: Vec::new(),
        file_line_starts: Vec::new(),
        foreign_file_owners: Vec::new(),
        type_defs: SymbolTable::new(),
        globals: SymbolTable::new(),
        funcs,
        impl_rules: Vec::new(),
        global_init_order: Vec::new(),
        init_func: None,
        test_init: None,
        well_known_types: Vec::new(),
    };
    let err = tables
        .validate(false)
        .expect_err("out-of-bounds Rvalue::PackageConst must fail BCU validation");
    assert!(
        matches!(err, BcuValidationError::DepSlotOutOfBounds { slot: 99, .. }),
        "expected DepSlotOutOfBounds(99), got {err:?}"
    );
}

#[test]
fn effects_purity_tracks_package_token_and_inline_package_wrapper() {
    // Direct `reflect.Package.current()` used to look up and call an impure function inside `$init`.
    let direct_src = r#"
function impure_io() -> int {
    let _ = baml.fs.read("x");
    1
}

let BAD_DIRECT: int = {
    let p = reflect.Package.current();
    let f = p.get_function<() -> int>("root.impure_io");
    f()
};
"#;
    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();
    let root = db
        .add_source_root(SourceRootSpec::new(
            Path::new("/bep105-effects-direct"),
            SourceRootKind::Workspace,
        ))
        .expect("root");
    db.add_or_update_file_in(
        root,
        Path::new("/bep105-effects-direct/main.baml"),
        direct_src,
    )
    .expect("file");
    assert!(
        !baml_compiler2_hir_ty::effects::source_package_has_pure_init_and_impls(&db, root),
        "direct `reflect.Package.current()` calling an impure function in `$init` must NOT be pure"
    );

    // User `inline function` returning `reflect.Package.current()` used inside `$init`.
    let wrapper_src = r#"
function impure_io() -> int {
    let _ = baml.fs.read("x");
    1
}

inline function my_pkg() -> reflect.Package throws never {
    reflect.Package.current()
}

let BAD_WRAPPER: int = {
    let p = my_pkg();
    let f = p.get_function<() -> int>("root.impure_io");
    f()
};
"#;
    let mut db2 = ProjectDatabase::new();
    db2.ensure_stdlib_sources();
    let root2 = db2
        .add_source_root(SourceRootSpec::new(
            Path::new("/bep105-effects-wrapper"),
            SourceRootKind::Workspace,
        ))
        .expect("root");
    db2.add_or_update_file_in(
        root2,
        Path::new("/bep105-effects-wrapper/main.baml"),
        wrapper_src,
    )
    .expect("file");
    assert!(
        !baml_compiler2_hir_ty::effects::source_package_has_pure_init_and_impls(&db2, root2),
        "inline wrapper returning `reflect.Package.current()` calling an impure function in `$init` must NOT be pure"
    );
}

#[test]
fn tagged_string_inline_function_participates_in_inline_analysis() {
    let src = r#"
//baml:tagged_string
inline function tag_site(body: () -> baml.TaggedString) -> string throws never {
    let _ = body;
    `${__FILE__}:${__LINE__}`
}

function caller() -> string throws never {
    tag_site`hello`
}
"#;
    let errs = single_pkg_errors(src);
    assert!(
        errs.is_empty(),
        "tagged_string inline function invocation must not trigger E0202 or errors, got: {errs:#?}"
    );

    // Recursive tagged_string inline function must be caught by E0201!
    let rec_src = r#"
//baml:tagged_string
inline function bad_tag(body: () -> baml.TaggedString) -> string throws never {
    let _ = body;
    bad_tag`again`
}
"#;
    let errs2 = single_pkg_errors(rec_src);
    assert_has_code(&errs2, DiagnosticId::RecursiveInlineFunction);
}

#[test]
fn log_emit_is_marked_internal_and_hidden_from_reflect() {
    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();
    let log_root = baml_compiler2_hir::package::lang_roots(&db)
        .get(baml_base::LangPackage::Log)
        .expect("log stdlib root");
    let log_bcu = baml_compiler2_mir::lower_package(&db, log_root, OptLevel::Zero)
        .as_ref()
        .expect("lower log package");
    let emit_fn = log_bcu
        .funcs
        .locals()
        .iter()
        .find(|lf| match &lf.key {
            FuncKey::Free(wire) => wire.name().as_str() == "_emit",
            _ => false,
        })
        .expect("log._emit local func exists in log .bcu");
    assert_eq!(
        emit_fn.body.origin,
        baml_bcu::mir::FunctionOrigin::Internal,
        "`//baml:internal` `log._emit` must have FunctionOrigin::Internal so reflect hides it"
    );
}

#[test]
fn bmeta_deserialize_rejects_out_of_bounds_inline_mir_file_id() {
    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();
    let root = db
        .add_source_root(
            SourceRootSpec::new(Path::new("/bep105-bad-bmeta"), SourceRootKind::Dependency)
                .named(Name::new("bad_bmeta")),
        )
        .expect("root");
    db.add_or_update_file_in(
        root,
        Path::new("/bep105-bad-bmeta/lib.baml"),
        "inline function f() -> int throws never { __LINE__ }\n",
    )
    .expect("file");
    let mut meta = export_interface(&db, root);
    meta.inline_mir.bodies[0].span =
        Some(baml_bcu::BcuSpan::new(baml_bcu::BcuFileId::new(99), 0, 1));
    let bytes = borsh::to_vec(&meta).expect("encode corrupted meta");
    let err = borsh::from_slice::<baml_bcu::BcuMeta>(&bytes)
        .expect_err("corrupted inline_mir BcuFileId must be rejected on deserialize");
    assert!(
        err.to_string().contains("BcuFileId(99)"),
        "unexpected error: {err}"
    );

    // Corrupted arity > locals.len() - 1 must also fail deserialization.
    let mut bad_arity = export_interface(&db, root);
    bad_arity.inline_mir.bodies[0].arity = 50;
    let bytes = borsh::to_vec(&bad_arity).expect("encode bad arity");
    let err = borsh::from_slice::<baml_bcu::BcuMeta>(&bytes)
        .expect_err("corrupted inline_mir arity must be rejected on deserialize");
    assert!(
        err.to_string().contains("arity 50"),
        "unexpected error: {err}"
    );

    // Corrupted BlockId in entry must also fail deserialization.
    let mut bad_block = export_interface(&db, root);
    if let baml_bcu::mir::MirFunctionKind::Bytecode(body) = &mut bad_block.inline_mir.bodies[0].kind
    {
        body.entry = baml_bcu::mir::BlockId(99);
    }
    let bytes = borsh::to_vec(&bad_block).expect("encode bad block");
    let err = borsh::from_slice::<baml_bcu::BcuMeta>(&bytes)
        .expect_err("corrupted inline_mir BlockId must be rejected on deserialize");
    assert!(
        err.to_string().contains("BlockId(99)"),
        "unexpected error: {err}"
    );

    // Non-bytecode exported inline body must fail deserialization.
    let mut bad_kind = export_interface(&db, root);
    bad_kind.inline_mir.bodies[0].kind = baml_bcu::mir::MirFunctionKind::Builtin {
        kind: baml_bcu::mir::BuiltinKind::Vm,
        native_key__vm_only: None,
        rust: None,
    };
    let bytes = borsh::to_vec(&bad_kind).expect("encode bad kind");
    let err = borsh::from_slice::<baml_bcu::BcuMeta>(&bytes)
        .expect_err("non-bytecode inline body must be rejected on deserialize");
    assert!(
        err.to_string().contains("MirFunctionKind::Bytecode"),
        "unexpected error: {err}"
    );

    // Empty blocks vector in inline bytecode body must fail deserialization.
    let mut empty_blocks = export_interface(&db, root);
    if let baml_bcu::mir::MirFunctionKind::Bytecode(body) =
        &mut empty_blocks.inline_mir.bodies[0].kind
    {
        body.blocks.clear();
    }
    let bytes = borsh::to_vec(&empty_blocks).expect("encode empty blocks");
    let err = borsh::from_slice::<baml_bcu::BcuMeta>(&bytes)
        .expect_err("empty inline bytecode body must be rejected on deserialize");
    assert!(
        err.to_string().contains("has no blocks"),
        "unexpected error: {err}"
    );

    // Malformed Call terminator with ntypeargs + has_trace > args.len() must fail deserialization.
    let mut bad_call_args = export_interface(&db, root);
    bad_call_args
        .inline_mir
        .funcs
        .push(baml_bcu::FuncKey::Free(baml_type::WireName::own(
            Vec::new(),
            Name::new("other"),
        )));
    let other_fid = baml_bcu::FuncId::new(
        u32::try_from(bad_call_args.inline_mir.funcs.len() - 1).expect("fits u32"),
    );
    if let baml_bcu::mir::MirFunctionKind::Bytecode(body) =
        &mut bad_call_args.inline_mir.bodies[0].kind
    {
        body.blocks[0].terminator = Some(baml_bcu::mir::Terminator::Call {
            callee: baml_bcu::mir::Operand::Constant(baml_bcu::mir::Constant::Function(other_fid)),
            args: Vec::new(),
            ntypeargs: 1,
            has_trace: true,
            destination: baml_bcu::mir::Place::Local(baml_bcu::mir::Local(0)),
            target: baml_bcu::mir::BlockId(0),
            unwind: None,
        });
    }
    let bytes = borsh::to_vec(&bad_call_args).expect("encode bad call args");
    let err = borsh::from_slice::<baml_bcu::BcuMeta>(&bytes)
        .expect_err("malformed call ntypeargs+has_trace must be rejected on deserialize");
    assert!(
        err.to_string().contains("exceeds args.len()"),
        "unexpected error: {err}"
    );

    // Unflattened direct self-call to same-package inline function `f` must fail deserialization.
    let mut self_call = export_interface(&db, root);
    self_call
        .inline_mir
        .funcs
        .push(baml_bcu::FuncKey::Free(baml_type::WireName::own(
            Vec::new(),
            Name::new("f"),
        )));
    let self_fid = baml_bcu::FuncId::new(
        u32::try_from(self_call.inline_mir.funcs.len() - 1).expect("fits u32"),
    );
    if let baml_bcu::mir::MirFunctionKind::Bytecode(body) = &mut self_call.inline_mir.bodies[0].kind
    {
        body.blocks[0].terminator = Some(baml_bcu::mir::Terminator::Call {
            callee: baml_bcu::mir::Operand::Constant(baml_bcu::mir::Constant::Function(self_fid)),
            args: Vec::new(),
            ntypeargs: 0,
            has_trace: false,
            destination: baml_bcu::mir::Place::Local(baml_bcu::mir::Local(0)),
            target: baml_bcu::mir::BlockId(0),
            unwind: None,
        });
    }
    let bytes = borsh::to_vec(&self_call).expect("encode unflattened self call");
    let err = borsh::from_slice::<baml_bcu::BcuMeta>(&bytes)
        .expect_err("unflattened same-package inline call must be rejected on deserialize");
    assert!(
        err.to_string().contains("unflattened direct call"),
        "unexpected error: {err}"
    );

    // Empty or non-increasing file_line_starts table must fail deserialization.
    let mut bad_lines = export_interface(&db, root);
    bad_lines.inline_mir.file_line_starts[0].clear();
    let bytes = borsh::to_vec(&bad_lines).expect("encode empty line starts");
    let err = borsh::from_slice::<baml_bcu::BcuMeta>(&bytes)
        .expect_err("empty file_line_starts must be rejected on deserialize");
    assert!(
        err.to_string().contains("file_line_starts[0]"),
        "unexpected error: {err}"
    );
}

#[test]
fn effects_handles_non_package_returning_inline_and_preserves_callback_holes() {
    let src = r#"
function impure_io() -> int {
    let _ = baml.fs.read("x");
    1
}

inline function run_via_pkg() -> int {
    let f = reflect.Package.current().get_function<() -> int>("root.impure_io");
    f()
}

inline function wrap_cb(f: () -> unknown throws never) -> () -> unknown throws never {
    let _ = __LINE__;
    f
}

function invoke_cb(f: () -> unknown throws never) -> unknown throws never {
    wrap_cb(f)()
}

let BAD_NON_PKG: int = run_via_pkg();
"#;
    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();
    let root = db
        .add_source_root(SourceRootSpec::new(
            Path::new("/bep105-effects-cb"),
            SourceRootKind::Workspace,
        ))
        .expect("root");
    let file = db
        .add_or_update_file_in(root, Path::new("/bep105-effects-cb/main.baml"), src)
        .expect("file");
    assert!(
        !baml_compiler2_hir_ty::effects::source_package_has_pure_init_and_impls(&db, root),
        "inline function calling reflect.Package.current().get_function and returning int must taint $init"
    );
    let invoke_loc = baml_compiler2_hir::item_data::file_functions(&db, file)
        .iter()
        .copied()
        .find(|&f| {
            baml_compiler2_hir::item_data::function_data(&db, f)
                .name
                .as_str()
                == "invoke_cb"
        })
        .expect("invoke_cb");
    let analysis = baml_compiler2_hir_ty::effects::function_analysis(&db, invoke_loc);
    assert!(
        analysis
            .effects
            .holes
            .iter()
            .any(|h| matches!(h, baml_compiler2_hir_ty::effects::Hole::Param(_))),
        "invoke_cb must preserve Hole::Param(f) through wrap_cb, got: {:?}",
        analysis.effects
    );
}

#[test]
fn e0202_closure_hint_does_not_shadow_callee_name() {
    let errs = single_pkg_errors(
        r#"
inline function emit(emit: string) -> string throws never {
    `${__LINE__}:${emit}`
}

function bad() -> void {
    let f = emit;
    let _ = f;
}
"#,
    );
    let msg = errs
        .iter()
        .find(|d| d.id == DiagnosticId::CallSiteInlineFunctionValue)
        .expect("E0202 expected")
        .message
        .clone();
    assert!(
        msg.contains("(emit_arg) -> { emit(emit_arg) }"),
        "expected non-shadowing closure hint, got: {msg}"
    );
}

#[test]
fn o2_mounted_inline_private_helper_reconstructs_interner_without_panicking() {
    let mut src_db = ProjectDatabase::new();
    src_db.ensure_stdlib_sources();
    let dep_root = src_db
        .add_source_root(
            SourceRootSpec::new(Path::new("/bep105-mount-priv"), SourceRootKind::Dependency)
                .named(Name::new("privlib")),
        )
        .expect("dep");
    src_db
        .add_or_update_file_in(
            dep_root,
            Path::new("/bep105-mount-priv/lib.baml"),
            r#"
function _secret(x: int) -> int throws never { x + 1 }
inline function wrap(x: int) -> (int, int) throws never { (_secret(x), __LINE__) }
"#,
        )
        .expect("file");
    let bytes = export_interface(&src_db, dep_root)
        .encode_artifact()
        .expect("encode bmeta");

    let mut dst_db = ProjectDatabase::new();
    dst_db.ensure_stdlib_sources();
    let mounted = dst_db
        .add_source_root(
            SourceRootSpec::new(Path::new("/mounted/privlib"), SourceRootKind::Dependency)
                .named(Name::new("privlib"))
                .served_from(bytes),
        )
        .expect("mount");
    let app = dst_db
        .add_source_root(
            SourceRootSpec::new(Path::new("/bep105-mount-app"), SourceRootKind::Workspace)
                .named(Name::new("app"))
                .depending_on(vec![baml_base::Dependency {
                    name: Name::new("privlib"),
                    root: mounted,
                }]),
        )
        .expect("app");
    dst_db
        .add_or_update_file_in(
            app,
            Path::new("/bep105-mount-app/main.baml"),
            "function main() -> (int, int) throws never { privlib.wrap(41) }\n",
        )
        .expect("main");
    let bcu = baml_compiler2_mir::lower_package(&dst_db, app, OptLevel::Two)
        .as_ref()
        .expect("O2 lowering against mounted private helper must succeed without panicking");
    bcu.validate(false).expect("O2 BCU validates cleanly");
}

#[test]
fn mounted_log_wrapper_does_not_inherit_caller_package_effects() {
    let mut src_db = ProjectDatabase::new();
    src_db.ensure_stdlib_sources();
    let dep_root = src_db
        .add_source_root(
            SourceRootSpec::new(
                Path::new("/bep105-mount-logwrap"),
                SourceRootKind::Dependency,
            )
            .named(Name::new("logwrap")),
        )
        .expect("dep");
    src_db
        .add_or_update_file_in(
            dep_root,
            Path::new("/bep105-mount-logwrap/lib.baml"),
            "inline function note(msg: string) -> void throws never { log.info(msg) }\n",
        )
        .expect("file");
    let bytes = export_interface(&src_db, dep_root)
        .encode_artifact()
        .expect("encode bmeta");

    let mut dst_db = ProjectDatabase::new();
    dst_db.ensure_stdlib_sources();
    let mounted = dst_db
        .add_source_root(
            SourceRootSpec::new(Path::new("/mounted/logwrap"), SourceRootKind::Dependency)
                .named(Name::new("logwrap"))
                .served_from(bytes),
        )
        .expect("mount");
    let app = dst_db
        .add_source_root(
            SourceRootSpec::new(Path::new("/bep105-mount-logapp"), SourceRootKind::Workspace)
                .named(Name::new("app"))
                .depending_on(vec![baml_base::Dependency {
                    name: Name::new("logwrap"),
                    root: mounted,
                }]),
        )
        .expect("app");
    let file = dst_db
        .add_or_update_file_in(
            app,
            Path::new("/bep105-mount-logapp/main.baml"),
            r#"
function disk_reader() -> string throws baml.errors.Io {
    baml.fs.read("x.txt")
}

let X: int = {
    logwrap.note("init");
    1
}

function caller() -> void throws never {
    logwrap.note("hi")
}
"#,
        )
        .expect("main");

    let caller_loc = baml_compiler2_hir::item_data::file_functions(&dst_db, file)
        .iter()
        .copied()
        .find(|&f| {
            baml_compiler2_hir::item_data::function_data(&dst_db, f)
                .name
                .as_str()
                == "caller"
        })
        .expect("caller");
    let analysis = baml_compiler2_hir_ty::effects::function_analysis(&dst_db, caller_loc);
    assert!(
        analysis
            .effects
            .tags
            .iter()
            .all(|tag| tag.name() != "FsRead"),
        "mounted inline wrapper around `log.info` must preserve uses_package=false and not inherit unrelated caller package FsRead effects: {:?}",
        analysis.effects
    );
    assert!(
        baml_compiler2_hir_ty::effects::source_package_has_pure_init_and_impls(&dst_db, app),
        "calling mounted `log.info` wrapper from `$init` must not taint `$init` with unrelated caller package effects"
    );
}

#[test]
fn log_info_emits_zero_package_const_in_expanded_bcu() {
    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();
    let root = db
        .add_source_root(
            SourceRootSpec::new(
                Path::new("/bep105-log-no-pkgconst"),
                SourceRootKind::Workspace,
            )
            .named(Name::new("shop")),
        )
        .expect("root");
    db.add_or_update_file_in(
        root,
        Path::new("/bep105-log-no-pkgconst/main.baml"),
        r#"
function greet() -> void throws never {
    log.info("hello");
    log.debug("dbg");
}
"#,
    )
    .expect("file");

    for opt in [OptLevel::Zero, OptLevel::Two] {
        let bcu = baml_compiler2_mir::lower_package(&db, root, opt)
            .as_ref()
            .expect("lowering succeeds");
        bcu.validate(false).expect("bcu validates");
        for func in bcu.funcs.locals() {
            if let baml_bcu::mir::MirFunctionKind::Bytecode(body) = &func.body.kind {
                for block in &body.blocks {
                    for stmt in &block.statements {
                        assert!(
                            !matches!(
                                stmt.kind,
                                baml_bcu::mir::StatementKind::Assign {
                                    value: baml_bcu::mir::Rvalue::PackageConst(_),
                                    ..
                                }
                            ),
                            "log.* expansion at {opt:?} must NOT emit Rvalue::PackageConst (found in {:?}): {stmt:?}",
                            func.key
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn inline_trust_me_bro_rejected_outside_stdlib() {
    let errs = single_pkg_errors(
        r#"
//baml:trust_me_bro
inline function user_tmb() -> int throws never {
    `
        bb0: {
            _0 = const 1;
            return;
        }
    `
}
"#,
    );
    assert!(
        errs.iter()
            .any(|d| d.id == DiagnosticId::InvalidInlineTarget),
        "expected E0200 on non-stdlib `//baml:trust_me_bro inline function`, got: {errs:?}"
    );
}

#[test]
fn bare_capture_of_reflect_package_current_and_wrapper_rejected_with_e0202() {
    let errs = single_pkg_errors(
        r#"
inline function my_pkg() -> reflect.Package throws never {
    reflect.Package.current()
}

function bad1() -> void {
    let f = reflect.Package.current;
    let _ = f;
}

function bad2() -> void {
    let g = my_pkg;
    let _ = g;
}
"#,
    );
    let e0202_count = errs
        .iter()
        .filter(|d| d.id == DiagnosticId::CallSiteInlineFunctionValue)
        .count();
    assert_eq!(
        e0202_count, 2,
        "expected E0202 for both bare `reflect.Package.current` and bare `my_pkg`, got: {errs:?}"
    );
}

#[test]
fn old_double_underscore_package_is_not_a_site_token() {
    let errs = single_pkg_errors(
        r#"
function bad() -> unknown {
    __PACKAGE__
}
"#,
    );
    assert!(
        !errs.is_empty(),
        "`__PACKAGE__` must not resolve as a built-in site token (only `__PACKAGE_NAME__` exists)"
    );
}
