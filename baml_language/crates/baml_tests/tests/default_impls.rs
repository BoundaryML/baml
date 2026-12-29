//! Comprehensive compile-time, coherence, `.bmeta` round-trip, multi-package
//! 14-row resolution table, parser/formatter, and MIR devirtualization tests
//! for BEP-104 (`default implements<T> I for T`).

use std::path::Path;

use baml_base::{Dependency, Name, SourceRoot, SourceRootKind};
use baml_bcu::{FuncId, FuncKey, LocalTypeDecl, mir::OptLevel};
use baml_compiler_diagnostics::{Diagnostic, DiagnosticId, Severity};
use baml_compiler2_hir_ty::package_interface::export_interface;
use baml_db::{
    CheckedWorld, ProjectDatabase, ProjectDiagnostics, SourceRootSpec, collect_diagnostics,
};
use baml_tests::engine::TestDbExt;

fn error_diagnostics(db: &ProjectDatabase) -> Vec<Diagnostic> {
    collect_diagnostics(db)
        .into_iter()
        .filter(|d| d.severity == Severity::Error)
        .collect()
}

fn single_pkg_errors(source: &str) -> Vec<Diagnostic> {
    let mut db = ProjectDatabase::new();
    db.workspace(Path::new("/bep-104-single"));
    db.file("main.baml", source);
    error_diagnostics(&db)
}

fn assert_clean(db: &ProjectDatabase) {
    let errs = error_diagnostics(db);
    assert!(
        errs.is_empty(),
        "expected zero error diagnostics, got:\n{errs:#?}"
    );
}

fn add_pkg(
    db: &mut ProjectDatabase,
    name: &str,
    kind: SourceRootKind,
    deps: Vec<(&str, SourceRoot)>,
    file_name: &str,
    source: &str,
) -> SourceRoot {
    let dir = Path::new("/pkgs").join(name);
    let root = db
        .add_source_root(
            SourceRootSpec::new(&dir, kind)
                .named(Name::new(name))
                .depending_on(
                    deps.into_iter()
                        .map(|(n, r)| Dependency {
                            name: Name::new(n),
                            root: r,
                        })
                        .collect(),
                ),
        )
        .expect("add_source_root");
    db.add_or_update_file_in(root, &dir.join(file_name), source)
        .expect("add_or_update_file_in");
    root
}

fn assert_has_code(errs: &[Diagnostic], id: DiagnosticId) {
    assert!(
        errs.iter().any(|d| d.id == id),
        "expected diagnostic {:?} ({}), got:\n{errs:#?}",
        id,
        id.code()
    );
}

// ── 1. Parser & formatter ────────────────────────────────────────────────────

#[test]
fn parser_and_formatter_handle_default_implements_and_contextual_default() {
    let src = r#"interface Check {
    function check(self) -> int throws never;
}

default implements<T> Check for T {
    function check(self) -> int throws never {
        let default = 42;
        default
    }
}
"#;
    let formatted =
        baml_fmt::format(src, &baml_fmt::FormatOptions::default()).expect("format succeeds");
    assert!(
        formatted.contains("default implements<T> Check for T"),
        "formatted output should preserve `default implements<T> Check for T`:\n{formatted}"
    );
    // Idempotence.
    let formatted2 = baml_fmt::format(&formatted, &baml_fmt::FormatOptions::default())
        .expect("second format succeeds");
    assert_eq!(formatted, formatted2);

    // `default implement<T>` alias also parses cleanly and formats to `default implements<T>`.
    let alias_src = "interface I { function m(self) -> int throws never; }\ndefault implement<T> I for T { function m(self) -> int throws never { 1 } }\n";
    let formatted_alias = baml_fmt::format(alias_src, &baml_fmt::FormatOptions::default())
        .expect("format alias succeeds");
    assert!(
        formatted_alias.contains("default implements<T> I for T"),
        "formatted alias:\n{formatted_alias}"
    );

    // Type-check both cleanly.
    assert!(single_pkg_errors(src).is_empty());
    assert!(single_pkg_errors(alias_src).is_empty());
}

// ── 2. Coherence & validity rules ────────────────────────────────────────────

#[test]
fn coherence_orphan_default_implements_rejected() {
    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();
    let dep = add_pkg(
        &mut db,
        "dep",
        SourceRootKind::Dependency,
        vec![],
        "check.baml",
        "interface Check { function check(self) -> int throws never; }",
    );
    let _app = add_pkg(
        &mut db,
        "app",
        SourceRootKind::Workspace,
        vec![("dep", dep)],
        "main.baml",
        "default implements<T> dep.Check for T { function check(self) -> int throws never { 0 } }",
    );
    let errs = error_diagnostics(&db);
    assert_has_code(&errs, DiagnosticId::ImplViolatesOrphanRule);
}

#[test]
fn coherence_duplicate_default_implements_rejected() {
    let errs = single_pkg_errors(
        r#"
interface Check {
    function check(self) -> int throws never;
}
default implements<T> Check for T {
    function check(self) -> int throws never { 1 }
}
default implements<T> Check for T {
    function check(self) -> int throws never { 2 }
}
"#,
    );
    assert_has_code(&errs, DiagnosticId::OverlappingImplements);
}

#[test]
fn coherence_bounded_and_non_universal_targets_rejected() {
    // Bounded `<T extends Foo>`
    let errs = single_pkg_errors(
        r#"
interface Foo {}
interface Check { function check(self) -> int throws never; }
default implements<T extends Foo> Check for T {
    function check(self) -> int throws never { 1 }
}
"#,
    );
    assert_has_code(&errs, DiagnosticId::InvalidDefaultImpl);

    // Concrete target `for int`
    let errs = single_pkg_errors(
        r#"
interface Check { function check(self) -> int throws never; }
default implements Check for int {
    function check(self) -> int throws never { 1 }
}
"#,
    );
    assert_has_code(&errs, DiagnosticId::InvalidDefaultImpl);

    // Constructor target `for T[]`
    let errs = single_pkg_errors(
        r#"
interface Check { function check(self) -> int throws never; }
default implements<T> Check for T[] {
    function check(self) -> int throws never { 1 }
}
"#,
    );
    assert_has_code(&errs, DiagnosticId::InvalidDefaultImpl);

    // Generic interface `Generic<T>`
    let errs = single_pkg_errors(
        r#"
interface Generic<U> { function get(self) -> int throws never; }
default implements<T> Generic<T> for T {
    function get(self) -> int throws never { 1 }
}
"#,
    );
    assert_has_code(&errs, DiagnosticId::InvalidDefaultImpl);
}

#[test]
fn coherence_incomplete_method_and_super_interface_rules() {
    // Missing required method -> E0114
    let errs = single_pkg_errors(
        r#"
interface Check {
    function check(self) -> int throws never;
}
default implements<T> Check for T {}
"#,
    );
    assert_has_code(&errs, DiagnosticId::MissingInterfaceMethod);

    // Requires ordinary super-interface without default implements -> E0125
    let errs = single_pkg_errors(
        r#"
interface Super {
    function s(self) -> int throws never;
}
interface Sub requires Super {
    function sub(self) -> int throws never;
}
default implements<T> Sub for T {
    function sub(self) -> int throws never { 1 }
}
"#,
    );
    assert_has_code(&errs, DiagnosticId::MissingRequiredInterface);

    // Requires super-interface WITH its own default implements -> valid!
    let errs = single_pkg_errors(
        r#"
interface Super {
    function s(self) -> int throws never;
}
default implements<T> Super for T {
    function s(self) -> int throws never { 1 }
}
interface Sub requires Super {
    function sub(self) -> int throws never;
}
default implements<T> Sub for T {
    function sub(self) -> int throws never { self.s() + 1 }
}
"#,
    );
    assert!(errs.is_empty(), "expected clean compile, got:\n{errs:#?}");
}

#[test]
fn coherence_abstract_associated_type_rejected() {
    let errs = single_pkg_errors(
        r#"
interface HasAssoc {
    type Item;
    function get(self) -> int throws never;
}
default implements<T> HasAssoc for T {
    type Item = int;
    function get(self) -> int throws never { 1 }
}
"#,
    );
    assert_has_code(&errs, DiagnosticId::InvalidDefaultImpl);
}

#[test]
fn inherent_method_collision_rejected_for_user_and_baml_defaults() {
    // Colliding with `baml.ops.Equals` (`eq`, `neq`, `hash`)
    for method_sig in [
        "function eq(self, other: Self) -> bool throws never { false }",
        "function neq(self, other: Self) -> bool throws never { false }",
        "function hash(self) -> int throws never { 0 }",
    ] {
        let errs = single_pkg_errors(&format!("class Bad {{\n    {method_sig}\n}}"));
        assert_has_code(&errs, DiagnosticId::InherentMethodCollidesWithDefaultImpl);
    }

    // Colliding with directly imported `validate.Check`
    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();
    let validate = add_pkg(
        &mut db,
        "validate",
        SourceRootKind::Dependency,
        vec![],
        "check.baml",
        r#"
interface Check {
    function check(self) -> string throws never;
}
default implements<T> Check for T {
    function check(self) -> string throws never { "default" }
}
"#,
    );
    let _billing = add_pkg(
        &mut db,
        "billing",
        SourceRootKind::Workspace,
        vec![("validate", validate)],
        "bad.baml",
        r#"
class Bad {
    function check(self) -> bool throws never { true }
}
"#,
    );
    let errs = error_diagnostics(&db);
    assert_has_code(&errs, DiagnosticId::InherentMethodCollidesWithDefaultImpl);
    assert!(
        errs.iter()
            .any(|d| d.message.contains("implements validate.Check")),
        "expected diagnostic advising `implements validate.Check`, got:\n{errs:#?}"
    );
}

// ── 3. All 14 rows of BEP-104's resolution table ─────────────────────────────

struct MultiPkgWorld {
    db: ProjectDatabase,
    validate: SourceRoot,
    lint: SourceRoot,
    audit: SourceRoot,
    orders: SourceRoot,
    billing: SourceRoot,
}

impl MultiPkgWorld {
    fn new() -> Self {
        let mut db = ProjectDatabase::new();
        db.ensure_stdlib_sources();
        let validate = add_pkg(
            &mut db,
            "validate",
            SourceRootKind::Dependency,
            vec![],
            "check.baml",
            r#"
class ValidationError { message: string }
interface Check {
    function check(self) -> ValidationError[] throws never;
}
default implements<T> Check for T {
    function check(self) -> ValidationError[] throws never {
        [ValidationError { message: "validate-default" }]
    }
}
function check_all<T>(v: T) -> ValidationError[] throws never {
    v.upcast<Check>().check()
}
"#,
        );

        let lint = add_pkg(
            &mut db,
            "lint",
            SourceRootKind::Dependency,
            vec![],
            "check.baml",
            r#"
class Warning { text: string }
interface Check {
    function check(self) -> Warning[] throws never;
}
default implements<T> Check for T {
    function check(self) -> Warning[] throws never {
        [Warning { text: "lint-default" }]
    }
}
"#,
        );

        let audit = add_pkg(
            &mut db,
            "audit",
            SourceRootKind::Dependency,
            vec![],
            "my_check.baml",
            r#"
interface MyCheck {
    function check(self) -> bool throws never;
}
"#,
        );

        // `orders` depends ONLY on `audit` — NOT on `validate` or `lint`!
        let orders = add_pkg(
            &mut db,
            "orders",
            SourceRootKind::Dependency,
            vec![("audit", audit)],
            "models.baml",
            r#"
class Order {
    id: string,
}
class CustomOrder {
    id: string,
    function check(self) -> bool throws never { self.id.length() > 0 }
}
class Invoice {
    id: string,
    implements audit.MyCheck {
        function check(self) -> bool throws never { true }
    }
}
"#,
        );

        // `billing` depends on `validate`
        let billing = add_pkg(
            &mut db,
            "billing",
            SourceRootKind::Dependency,
            vec![("validate", validate)],
            "money.baml",
            r#"
class Money {
    cents: int,
    implements validate.Check {
        function check(self) -> validate.ValidationError[] throws never { [] }
    }
}
"#,
        );

        Self {
            db,
            validate,
            lint,
            audit,
            orders,
            billing,
        }
    }

    fn add_caller(
        &mut self,
        name: &str,
        deps: Vec<(&str, SourceRoot)>,
        source: &str,
    ) -> SourceRoot {
        add_pkg(
            &mut self.db,
            name,
            SourceRootKind::Workspace,
            deps,
            "main.baml",
            source,
        )
    }
}

#[test]
fn resolution_table_all_14_rows() {
    // Rows 1 & 2: [orders, validate] -> `order.check()` & `order.to_string()`
    {
        let mut w = MultiPkgWorld::new();
        w.add_caller(
            "caller_1_2",
            vec![("orders", w.orders), ("validate", w.validate)],
            r#"
function f(order: orders.Order) -> (validate.ValidationError[], string) throws never {
    (order.check(), order.to_string())
}
"#,
        );
        assert_clean(&w.db);
    }

    // Rows 3 & 4: [billing, validate] -> `money.check()` & `money.upcast<validate.Check>().check()`
    {
        let mut w = MultiPkgWorld::new();
        w.add_caller(
            "caller_3_4",
            vec![("billing", w.billing), ("validate", w.validate)],
            r#"
function f(money: billing.Money) -> (validate.ValidationError[], validate.ValidationError[]) throws never {
    (money.check(), money.upcast<validate.Check>().check())
}
"#,
        );
        assert_clean(&w.db);
    }

    // Row 5: [orders, validate, audit] -> `invoice.check()` is E0121 Ambiguous
    {
        let mut w = MultiPkgWorld::new();
        w.add_caller(
            "caller_5",
            vec![
                ("orders", w.orders),
                ("validate", w.validate),
                ("audit", w.audit),
            ],
            r#"
function f(invoice: orders.Invoice) -> unknown throws never {
    invoice.check()
}
"#,
        );
        let errs = error_diagnostics(&w.db);
        assert_has_code(&errs, DiagnosticId::AmbiguousInterfaceMethod);
    }

    // Rows 6 & 7: [orders, validate, audit] -> disambiguated with `.upcast<...>()`
    {
        let mut w = MultiPkgWorld::new();
        w.add_caller(
            "caller_6_7",
            vec![
                ("orders", w.orders),
                ("validate", w.validate),
                ("audit", w.audit),
            ],
            r#"
function f(invoice: orders.Invoice) -> (bool, validate.ValidationError[]) throws never {
    (invoice.upcast<audit.MyCheck>().check(), invoice.upcast<validate.Check>().check())
}
"#,
        );
        assert_clean(&w.db);
    }

    // Row 8: [orders, validate] -> `custom_order.check()` is E0121 Ambiguous with UFCS + upcast hints
    {
        let mut w = MultiPkgWorld::new();
        w.add_caller(
            "caller_8",
            vec![("orders", w.orders), ("validate", w.validate)],
            r#"
function f(custom_order: orders.CustomOrder) -> unknown throws never {
    custom_order.check()
}
"#,
        );
        let errs = error_diagnostics(&w.db);
        assert_has_code(&errs, DiagnosticId::AmbiguousInterfaceMethod);
        assert!(
            errs.iter()
                .any(|d| d.message.contains(".check(obj)") && d.message.contains("upcast<")),
            "expected UFCS + upcast hint in E0121, got:\n{errs:#?}"
        );
    }

    // Rows 9 & 10: [orders, validate] -> UFCS `orders.CustomOrder.check(x)` & `x.upcast<validate.Check>().check()`
    {
        let mut w = MultiPkgWorld::new();
        w.add_caller(
            "caller_9_10",
            vec![("orders", w.orders), ("validate", w.validate)],
            r#"
function f(custom_order: orders.CustomOrder) -> (bool, validate.ValidationError[]) throws never {
    (orders.CustomOrder.check(custom_order), custom_order.upcast<validate.Check>().check())
}
"#,
        );
        assert_clean(&w.db);
    }

    // Row 11: [orders, validate, lint] -> `order.check()` is E0121 Ambiguous
    {
        let mut w = MultiPkgWorld::new();
        w.add_caller(
            "caller_11",
            vec![
                ("orders", w.orders),
                ("validate", w.validate),
                ("lint", w.lint),
            ],
            r#"
function f(order: orders.Order) -> unknown throws never {
    order.check()
}
"#,
        );
        let errs = error_diagnostics(&w.db);
        assert_has_code(&errs, DiagnosticId::AmbiguousInterfaceMethod);
    }

    // Row 12: [orders, validate, lint] -> `order.upcast<validate.Check>().check()` & `order.upcast<lint.Check>().check()`
    {
        let mut w = MultiPkgWorld::new();
        w.add_caller(
            "caller_12",
            vec![
                ("orders", w.orders),
                ("validate", w.validate),
                ("lint", w.lint),
            ],
            r#"
function f(order: orders.Order) -> (validate.ValidationError[], lint.Warning[]) throws never {
    (order.upcast<validate.Check>().check(), order.upcast<lint.Check>().check())
}
"#,
        );
        assert_clean(&w.db);
    }

    // Row 13: [orders] only (plus transitive `billing` which depends on `validate`, AND sibling using `validate`) -> `order.check()` FAILS (no leak!)
    {
        let mut w = MultiPkgWorld::new();
        // Sibling workspace package depends on `validate`: must NOT leak into `caller_13`!
        let _sibling = w.add_caller(
            "sibling",
            vec![("orders", w.orders), ("validate", w.validate)],
            "function g(o: orders.Order) -> validate.ValidationError[] throws never { o.check() }",
        );
        // `caller_13` depends on `orders` and `billing` (`billing` depends on `validate`,
        // so `validate` is a TRANSITIVE dependency only — must NOT leak!).
        w.add_caller(
            "caller_13",
            vec![("orders", w.orders), ("billing", w.billing)],
            r#"
function f(order: orders.Order) -> unknown throws never {
    order.check()
}
"#,
        );
        let errs = error_diagnostics(&w.db);
        assert!(
            !errs.is_empty(),
            "expected compile error for `order.check()` without direct `validate` dep"
        );
    }

    // Row 14: [orders] only (no `validate` or `lint`) -> `custom_order.check()` resolves to inherent `bool`
    {
        let mut w = MultiPkgWorld::new();
        w.add_caller(
            "caller_14",
            vec![("orders", w.orders)],
            r#"
function f(custom_order: orders.CustomOrder) -> bool throws never {
    custom_order.check()
}
"#,
        );
        assert_clean(&w.db);
    }
}

// ── 4. `.bmeta` round-trip & MIR devirtualization ────────────────────────────

#[test]
fn bmeta_persists_default_impl_and_mounted_consumer_resolves_it() {
    // 1. Compile `validate` from source and export its `.bmeta` artifact bytes.
    let mut src_db = ProjectDatabase::new();
    src_db.workspace(Path::new("/export-validate"));
    let validate_src = src_db.dependency("validate");
    src_db.file(
        "<builtin>/validate/check.baml",
        r#"
class Err { msg: string }
interface Check {
    function check(self) -> Err[] throws never;
}
default implements<T> Check for T {
    function check(self) -> Err[] throws never {
        [Err { msg: "from-bmeta" }]
    }
}
"#,
    );
    assert_clean(&src_db);
    let bmeta = export_interface(&src_db, validate_src);
    let bytes = bmeta.encode_artifact().expect("encode .bmeta");

    // 2. Mount ONLY the `.bmeta` bytes in a fresh database with ZERO source for `validate`.
    let mut dst_db = ProjectDatabase::new();
    dst_db.ensure_stdlib_sources();
    let mounted_validate = dst_db
        .add_source_root(
            SourceRootSpec::new(Path::new("/mounted/validate"), SourceRootKind::Dependency)
                .named(Name::new("validate"))
                .served_from(bytes),
        )
        .expect("mount validate .bmeta");
    let _app = add_pkg(
        &mut dst_db,
        "app",
        SourceRootKind::Workspace,
        vec![("validate", mounted_validate)],
        "main.baml",
        r#"
class Order { id: string }
function run(o: Order) -> validate.Err[] throws never {
    o.check()
}
function run_generic<T>(x: T) -> validate.Err[] throws never {
    x.upcast<validate.Check>().check()
}
"#,
    );
    assert_clean(&dst_db);

    // 3. Also verify inherent-collision check works against a mounted `.bmeta` dependency!
    let _bad_app = add_pkg(
        &mut dst_db,
        "bad_app",
        SourceRootKind::Workspace,
        vec![("validate", mounted_validate)],
        "main.baml",
        r#"
class Bad {
    function check(self) -> bool throws never { true }
}
"#,
    );
    let errs = error_diagnostics(&dst_db);
    assert_has_code(&errs, DiagnosticId::InherentMethodCollidesWithDefaultImpl);
}

#[test]
fn mir_decide_direct_for_concrete_and_devirtualizes_inlined_generic() {
    let mut w = MultiPkgWorld::new();
    let app = w.add_caller(
        "mir_app",
        vec![
            ("orders", w.orders),
            ("billing", w.billing),
            ("validate", w.validate),
        ],
        r#"
function direct_order(o: orders.Order) -> validate.ValidationError[] throws never {
    o.check()
}
function direct_money(m: billing.Money) -> validate.ValidationError[] throws never {
    m.check()
}
function via_generic_order(o: orders.Order) -> validate.ValidationError[] throws never {
    validate.check_all(o)
}
function via_generic_money(m: billing.Money) -> validate.ValidationError[] throws never {
    validate.check_all(m)
}
"#,
    );
    let diagnostics = ProjectDiagnostics::collect(&w.db);
    let serialized = CheckedWorld::check(&diagnostics, app)
        .expect("world checks")
        .serialize()
        .expect("serialize");
    let linked = serialized
        .decode_and_link(OptLevel::Two, false)
        .expect("link + optimize(Two)");

    // Verify `validate.Check` has `default_impl: Some(...)` and zero extra impl_rules for Order!
    let check_decl = linked
        .type_defs
        .iter()
        .find_map(|(_, td)| match &td.decl {
            LocalTypeDecl::Interface(decl) if td.name.as_str() == "Check" => Some(decl),
            _ => None,
        })
        .expect("Check interface present");
    assert!(
        check_decl.default_impl.is_some(),
        "Check should persist `default_impl` in BCU"
    );

    // Every one of the 4 concrete entrypoints must have ZERO `VirtualCall` terminators after O2!
    let pkg = linked.package(linked.root_package);
    for fn_name in [
        "direct_order",
        "direct_money",
        "via_generic_order",
        "via_generic_money",
    ] {
        let fid = (pkg.func_range.clone())
            .map(FuncId::new)
            .find(|&fid| {
                matches!(
                    &linked.func(fid).1.key,
                    FuncKey::Free(wn) if wn.name().as_str() == fn_name
                )
            })
            .unwrap_or_else(|| panic!("function `{fn_name}` not found"));
        let baml_bcu::mir::MirFunctionKind::Bytecode(body) = &linked.func(fid).1.body.kind else {
            panic!("expected bytecode body for {fn_name}");
        };
        let has_virtual = body.blocks.iter().any(|bb| {
            matches!(
                bb.terminator,
                Some(baml_bcu::mir::Terminator::VirtualCall { .. })
            )
        });
        assert!(
            !has_virtual,
            "`{fn_name}` should have devirtualized to direct call(s), but still has VirtualCall:\n{body:?}"
        );
    }
}

// ── 5. Audit regression tests (soundness, visibility, ambiguity, diagnostics) ─

/// Regression for Bug #1: `devirtualize` must NOT fall back to `default
/// implements` when an explicit blanket impl has an indeterminate bound such as
/// conditional tuple `baml.ops.Compare` on `Wrap<(int, int)>`.
#[test]
fn devirtualize_does_not_miscompile_tuple_compare_bounded_explicit_impl() {
    let mut db = ProjectDatabase::new();
    let app = db.workspace(Path::new("/bep-104-devirt-compare"));
    db.file(
        "main.baml",
        r#"
interface Check {
    function check(self) -> string throws never;
}

default implements<T> Check for T {
    function check(self) -> string throws never {
        "default"
    }
}

class Wrap<T> {
    value: T,
}

implements<T extends baml.ops.Compare> Check for Wrap<T> {
    function check(self) -> string throws never {
        "explicit-compare"
    }
}

function run_tuple() -> string throws never {
    let w = Wrap<(int, int)> { value: (1, 2) };
    w.upcast<Check>().check()
}
"#,
    );
    assert_clean(&db);

    let diagnostics = ProjectDiagnostics::collect(&db);
    let serialized = CheckedWorld::check(&diagnostics, app)
        .expect("world checks")
        .serialize()
        .expect("serialize");
    let linked = serialized
        .decode_and_link(OptLevel::One, false)
        .expect("link + optimize(One)");

    let check_default_fn = linked
        .type_defs
        .iter()
        .find_map(|(_, td)| match &td.decl {
            LocalTypeDecl::Interface(decl) if td.name.as_str() == "Check" => decl
                .methods
                .iter()
                .find(|m| m.name.as_str() == "check")
                .and_then(|m| decl.default_impl_method(m)),
            _ => None,
        })
        .expect("Check default_impl method present");

    let pkg = linked.package(linked.root_package);
    let fid = (pkg.func_range.clone())
        .map(FuncId::new)
        .find(|&fid| {
            matches!(
                &linked.func(fid).1.key,
                FuncKey::Free(wn) if wn.name().as_str() == "run_tuple"
            )
        })
        .expect("run_tuple present");
    let baml_bcu::mir::MirFunctionKind::Bytecode(body) = &linked.func(fid).1.body.kind else {
        panic!("expected bytecode body for run_tuple");
    };
    let calls_default_impl = body.blocks.iter().any(|bb| {
        matches!(
            &bb.terminator,
            Some(baml_bcu::mir::Terminator::Call {
                callee: baml_bcu::mir::Operand::Constant(baml_bcu::mir::Constant::Function(callee)),
                ..
            }) if *callee == check_default_fn
        )
    });
    let has_virtual = body.blocks.iter().any(|bb| {
        matches!(
            &bb.terminator,
            Some(baml_bcu::mir::Terminator::VirtualCall { .. })
        )
    });
    assert!(
        !calls_default_impl && has_virtual,
        "`run_tuple` at O1 must preserve VirtualCall for indeterminate `Wrap<(int, int)>` instead of falling back to `Check`'s `default implements`:\n{body:?}"
    );
}

/// Regression for Bug #2: `mounted_package_is_pure` and
/// `mounted_package_has_pure_init_and_impls` must inspect `default_impl`
/// methods on exported interfaces.
#[test]
fn mounted_package_with_impure_default_impl_is_not_pure() {
    let mut src_db = ProjectDatabase::new();
    src_db.workspace(Path::new("/export-impure-default"));
    let impure_src = src_db.dependency("impure_pkg");
    src_db.file(
        "<builtin>/impure_pkg/check.baml",
        r#"
interface Notify {
    function notify(self) -> null throws never;
}

default implements<T> Notify for T {
    function notify(self) -> null throws never {
        baml.io.print("notify")
    }
}
"#,
    );
    assert_clean(&src_db);
    let bmeta = export_interface(&src_db, impure_src);
    let bytes = bmeta.encode_artifact().expect("encode .bmeta");

    let mut dst_db = ProjectDatabase::new();
    dst_db.ensure_stdlib_sources();
    let mounted = dst_db
        .add_source_root(
            SourceRootSpec::new(Path::new("/mounted/impure_pkg"), SourceRootKind::Dependency)
                .named(Name::new("impure_pkg"))
                .served_from(bytes),
        )
        .expect("mount impure_pkg .bmeta");

    assert!(
        !baml_compiler2_hir_ty::effects::mounted_package_is_pure(&dst_db, mounted),
        "mounted package with impure `default implements` must NOT be reported pure"
    );
    assert!(
        !baml_compiler2_hir_ty::effects::mounted_package_has_pure_init_and_impls(&dst_db, mounted),
        "mounted package with impure `default implements` must NOT have pure init & impls"
    );
}

/// Regression for Bug #5: BOTH abstract and defaulted associated types are
/// forbidden on `default implements` in v1, and rejected blocks must not be
/// registered in `package_default_impls`.
#[test]
fn coherence_rejects_defaulted_associated_type_on_default_impl() {
    let mut db = ProjectDatabase::new();
    let root = db.workspace(Path::new("/bep-104-defaulted-assoc"));
    db.file(
        "main.baml",
        r#"
interface WithDefaultAssoc {
    type Out = int;
    function run(self) -> int throws never;
}

default implements<T> WithDefaultAssoc for T {
    function run(self) -> int throws never { 0 }
}
"#,
    );
    let errs = error_diagnostics(&db);
    assert_has_code(&errs, DiagnosticId::InvalidDefaultImpl);
    assert!(
        baml_compiler2_hir_ty::impls::package_default_impls(&db, root)
            .0
            .is_empty(),
        "rejected interface with defaulted associated type must NOT be registered in package_default_impls"
    );
}

/// Regression for Bug #6: fieldless `//baml:in_class_only` interfaces are
/// rejected on `default implements` and must NOT be registered in
/// `package_default_impls`.
#[test]
fn coherence_rejects_in_class_only_interface_on_default_impl() {
    let mut db = ProjectDatabase::new();
    let root = db.workspace(Path::new("/bep-104-in-class-only"));
    db.file(
        "main.baml",
        r#"
//baml:in_class_only
interface Marker {
    function tag(self) -> string throws never;
}

default implements<T> Marker for T {
    function tag(self) -> string throws never { "m" }
}
"#,
    );
    let errs = error_diagnostics(&db);
    assert!(
        !errs.is_empty(),
        "expected compile error for `default implements` on `//baml:in_class_only` interface"
    );
    assert!(
        baml_compiler2_hir_ty::impls::package_default_impls(&db, root)
            .0
            .is_empty(),
        "`//baml:in_class_only` interface must NOT be registered in package_default_impls"
    );
}

/// Regression for Bug #7: `type_member_candidates` / `ide::members_for_type`
/// must use `viewer`'s direct dependencies rather than the type's declaring
/// package.
#[test]
fn type_member_candidates_respects_viewer_direct_dependencies() {
    let mut w = MultiPkgWorld::new();
    let with_validate = w.add_caller(
        "viewer_with_validate",
        vec![("orders", w.orders), ("validate", w.validate)],
        r#"
function touch(o: orders.Order) -> orders.Order throws never { o }
"#,
    );
    let without_validate = w.add_caller(
        "viewer_without_validate",
        vec![("orders", w.orders), ("billing", w.billing)],
        r#"
function touch(o: orders.Order) -> orders.Order throws never { o }
"#,
    );
    assert_clean(&w.db);

    let order_def = baml_compiler2_hir::package::package_items(&w.db, w.orders)
        .namespaces
        .get(&Vec::new())
        .and_then(|ns| ns.types.get(&Name::new("Order")))
        .copied()
        .expect("orders.Order definition");

    let with_names: Vec<String> =
        baml_compiler2_hir_ty::ide::members_for_type(&w.db, with_validate, order_def)
            .into_iter()
            .map(|c| c.name.as_str().to_owned())
            .collect();
    assert!(
        with_names.iter().any(|n| n == "check"),
        "viewer depending on `validate` must see `check` on `orders.Order`: {with_names:?}"
    );

    let without_names: Vec<String> =
        baml_compiler2_hir_ty::ide::members_for_type(&w.db, without_validate, order_def)
            .into_iter()
            .map(|c| c.name.as_str().to_owned())
            .collect();
    assert!(
        !without_names.iter().any(|n| n == "check"),
        "viewer NOT depending on `validate` must NOT see `check` on `orders.Order` (even transitively via `billing`): {without_names:?}"
    );
}

/// Regression for Bug #8: on a partially-inferred receiver like `Box<?0>`, an
/// unrelated explicit impl (`audit.MyCheck`) must NOT silently shadow a
/// directly visible `default implements` (`validate.Check`); ambiguity (E0121)
/// must still be reported.
#[test]
fn partially_inferred_receiver_reports_ambiguity_with_default_impl() {
    let mut w = MultiPkgWorld::new();
    let _app = w.add_caller(
        "infer_ambig_app",
        vec![("validate", w.validate), ("audit", w.audit)],
        r#"
class Box<T> {
    items: T[],
}

implements<T> audit.MyCheck for Box<T> {
    function check(self) -> string throws never { "audit-box" }
}

function f() -> unknown throws never {
    let b = Box { items: [] };
    let r = b.check();
    b.items.push(1);
    r
}
"#,
    );
    let errs = error_diagnostics(&w.db);
    assert_has_code(&errs, DiagnosticId::AmbiguousInterfaceMethod);
}

/// Regression for Bug #9: an upstream class with an inherent `check()` method
/// that ALSO has an explicit `implements validate.Check` (where `validate.Check`
/// is a `default implements` interface) must still report E0121 on bare
/// `custom_order.check()`.
#[test]
fn upstream_inherent_plus_explicit_default_iface_impl_is_ambiguous() {
    // 3-package graph: `orders2` (declares inherent `CustomOrder.check`) ->
    // `validate2` (owns `Check` + `default implements` + explicit
    // `implements Check for orders2.CustomOrder`) -> `app2` (calls `c.check()`).
    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();
    let orders = add_pkg(
        &mut db,
        "orders2",
        SourceRootKind::Dependency,
        vec![],
        "orders.baml",
        r#"
class CustomOrder {
    id: string,
    function check(self) -> bool throws never { true }
}
"#,
    );
    let validate2 = add_pkg(
        &mut db,
        "validate2",
        SourceRootKind::Dependency,
        vec![("orders2", orders)],
        "validate.baml",
        r#"
interface Check {
    function check(self) -> string throws never;
}
default implements<T> Check for T {
    function check(self) -> string throws never { "default" }
}
implements Check for orders2.CustomOrder {
    function check(self) -> string throws never { "explicit" }
}
"#,
    );
    let _app = add_pkg(
        &mut db,
        "app2",
        SourceRootKind::Workspace,
        vec![("orders2", orders), ("validate2", validate2)],
        "main.baml",
        r#"
function bad(c: orders2.CustomOrder) -> unknown throws never {
    c.check()
}
"#,
    );
    let errs = error_diagnostics(&db);
    assert_has_code(&errs, DiagnosticId::AmbiguousInterfaceMethod);
}

/// Regression for Bug #10: calling a `Self`-restricted method from a `default
/// implements` interface (`baml.ops.Equals.eq`) on an existential receiver keeps
/// the `Self`-restricted diagnostic instead of generic "no member `eq`".
#[test]
fn existential_receiver_keeps_self_restricted_error_for_default_impl_eq() {
    let errs = single_pkg_errors(
        r#"
interface Foo {
    function id(self) -> int throws never;
}

function f(a: Foo, b: Foo) -> bool throws never {
    a.eq(b)
}
"#,
    );
    assert!(
        errs.iter().any(|d| d.message.contains("Self")),
        "expected Self-restricted diagnostic for `a.eq(b)` on existential `Foo`, got:\n{errs:#?}"
    );
}

// ── 6. CodeRabbit review regressions ─────────────────────────────────────────

/// `const cfg = env.default;` must lower to `baml.env.ref("default")` (not fail
/// parsing or resolve as an ordinary path) after `default` became a token kind.
#[test]
fn env_default_shorthand_lowers_to_env_ref() {
    let mut db = ProjectDatabase::new();
    db.workspace(Path::new("/bep-104-env-default"));
    db.file(
        "main.baml",
        r#"
const cfg = env.default;

function get_ref() -> baml.env.Ref throws never {
    cfg
}
"#,
    );
    assert_clean(&db);
}

/// Coherence must report E0132 for `implements<T extends dep.Check> J for T[]`
/// overlapping `implements J for int[]` for BOTH source and mounted `.bmeta`
/// dependencies.
#[test]
fn coherence_overlap_recognizes_universal_default_in_source_and_mounted_dep() {
    let dep_src = r#"
interface Check {
    function check(self) -> bool throws never;
}
default implements<T> Check for T {
    function check(self) -> bool throws never { true }
}
"#;
    let consumer_src = r#"
interface J {
    function j(self) -> int throws never;
}
implements<T extends dep.Check> J for T[] {
    function j(self) -> int throws never { 1 }
}
implements J for int[] {
    function j(self) -> int throws never { 2 }
}
"#;

    // 1. Source dependency
    let mut src_db = ProjectDatabase::new();
    src_db.ensure_stdlib_sources();
    let dep_root = add_pkg(
        &mut src_db,
        "dep",
        SourceRootKind::Dependency,
        vec![],
        "dep.baml",
        dep_src,
    );
    let _src_app = add_pkg(
        &mut src_db,
        "src_app",
        SourceRootKind::Workspace,
        vec![("dep", dep_root)],
        "main.baml",
        consumer_src,
    );
    assert_has_code(
        &error_diagnostics(&src_db),
        DiagnosticId::OverlappingImplements,
    );

    // 2. Mounted `.bmeta` dependency
    let mut export_db = ProjectDatabase::new();
    export_db.workspace(Path::new("/export-dep-overlap"));
    let export_dep = export_db.dependency("dep");
    export_db.file("<builtin>/dep/dep.baml", dep_src);
    assert_clean(&export_db);
    let bytes = export_interface(&export_db, export_dep)
        .encode_artifact()
        .expect("encode dep .bmeta");

    let mut mnt_db = ProjectDatabase::new();
    mnt_db.ensure_stdlib_sources();
    let mounted_dep = mnt_db
        .add_source_root(
            SourceRootSpec::new(Path::new("/mounted/dep"), SourceRootKind::Dependency)
                .named(Name::new("dep"))
                .served_from(bytes),
        )
        .expect("mount dep .bmeta");
    let _mnt_app = add_pkg(
        &mut mnt_db,
        "mnt_app",
        SourceRootKind::Workspace,
        vec![("dep", mounted_dep)],
        "main.baml",
        consumer_src,
    );
    assert_has_code(
        &error_diagnostics(&mnt_db),
        DiagnosticId::OverlappingImplements,
    );
}

/// `identity(x).upcast<Check>()` with `x: unknown` must NOT retain a
/// contradictory `Check` upper bound on the generic inference variable.
#[test]
fn upcast_to_default_impl_interface_through_generic_identity_on_unknown() {
    let errs = single_pkg_errors(
        r#"
interface Check {
    function check(self) -> bool throws never;
}
default implements<T> Check for T {
    function check(self) -> bool throws never { true }
}
function identity<T>(x: T) -> T throws never {
    x
}
function f(x: unknown) -> bool throws never {
    identity(x).upcast<Check>().check()
}
"#,
    );
    assert!(
        errs.is_empty(),
        "expected zero diagnostics for `identity(x).upcast<Check>()`, got:\n{errs:#?}"
    );
}

/// Type-qualified generic call `T.m(v)` when `Sub requires Base` and both have
/// `default implements` must resolve to `Sub` via root-wins (matching `v.m()`).
#[test]
fn type_qualified_generic_call_applies_requires_precedence_for_default_impls() {
    let errs = single_pkg_errors(
        r#"
interface Base {
    function m(self) -> int throws never;
}
default implements<T> Base for T {
    function m(self) -> int throws never { 1 }
}
interface Sub requires Base {
    function m(self) -> int throws never;
}
default implements<T> Sub for T {
    function m(self) -> int throws never { 2 }
}
function f<T>(v: T) -> int throws never {
    T.m(v)
}
"#,
    );
    assert!(
        errs.is_empty(),
        "expected `T.m(v)` to resolve to `Sub` via requires-precedence, got:\n{errs:#?}"
    );
}

/// Existential receiver `x: I` where `I` declares a `Self`-restricted method
/// `I.m(self, other: Self)` must report the `Self` restriction rather than
/// falling back to an unrelated universal default `D.m(self, other: unknown)`.
#[test]
fn existential_self_restricted_method_does_not_fall_back_to_unrelated_default() {
    let errs = single_pkg_errors(
        r#"
interface I {
    function m(self, other: Self) -> bool throws never;
}
interface D {
    function m(self, other: unknown) -> bool throws never;
}
default implements<T> D for T {
    function m(self, other: unknown) -> bool throws never { false }
}
function f(x: I) -> bool throws never {
    x.m(x)
}
"#,
    );
    assert!(
        errs.iter().any(|d| d.message.contains("Self")),
        "expected Self-restricted diagnostic for `x.m(x)` on `I`, got:\n{errs:#?}"
    );
}
