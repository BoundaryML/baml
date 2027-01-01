//! Fixtures and pipeline steps shared by the back-end suites
//! [`cranelift_e2e.rs`] and [`wasm_e2e.rs`].

use std::path::Path;

use baml_base::{SourceRoot, SourceRootKind};
use baml_bcu::{FuncId, FuncKey, mir::OptLevel};
use baml_compiler_diagnostics::Severity;
use baml_db::{CheckedWorld, ProjectDatabase, ProjectDiagnostics, SerializedProgram};
use baml_mir_linker::LinkedMirProgram;
use baml_tests::engine::TestDbExt;

mod packages;
use packages::add_pkg;

/// Asserts `db` has no error diagnostics, serializes `app`'s world to raw
/// `.bmeta` + `.bcu` artifact bytes and drops `db` before returning.
pub fn serialize_world_and_drop_db(db: ProjectDatabase, app: SourceRoot) -> SerializedProgram {
    let serialized = {
        let diagnostics = ProjectDiagnostics::collect(&db);
        let errors: Vec<_> = diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .collect();
        assert!(
            errors.is_empty(),
            "BAML fixture should have zero diagnostics:\n{errors:#?}"
        );
        CheckedWorld::check(&diagnostics, app)
            .expect("world checks clean")
            .serialize()
            .expect("serialize the world")
    };
    drop(db);
    serialized
}

/// 100% Salsa-free decoding, MIR linking, and post-link optimization.
pub fn decode_and_link(serialized: &SerializedProgram, opt: OptLevel) -> LinkedMirProgram {
    serialized
        .decode_and_link(opt, false)
        .expect("MIR link succeeds")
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

/// BAML source of `entry_fn`, which runs every registered test not matched by
/// `excludes`, `jobs` at a time, and throws the failures if there are any.
pub fn corpus_driver(entry_fn: &str, excludes: &[&str], jobs: u32) -> String {
    let excludes_literal: String = excludes
        .iter()
        .map(|pat| format!("{pat:?}"))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        r#"
function {entry_fn}() -> string {{
    let excludes: string[] = [{excludes_literal}];
    let report = testing.registry().run_filtered([], [], [], excludes, {jobs}, 30000, "off");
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
    )
}

/// Serializes the corpus suite `rel_files` from `crates/baml_tests/<root_dir>`
/// plus a [`corpus_driver`] named `entry_fn`.
pub fn corpus_suite(
    root_dir: &str,
    rel_files: &[&str],
    excludes: &[&str],
    entry_fn: &str,
) -> SerializedProgram {
    let baml_src_root = Path::new(env!("CARGO_MANIFEST_DIR")).join(root_dir);
    let mut db = baml_test_support::new_db();
    let app = db.workspace(Path::new("/baml-suite"));
    for &rel in rel_files {
        let full = baml_src_root.join(rel);
        let content = std::fs::read_to_string(&full)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", full.display()));
        db.file(rel, &content);
    }
    db.file("__test_driver.baml", &corpus_driver(entry_fn, excludes, 1));
    serialize_world_and_drop_db(db, app)
}

/// BEP-104 world: `validate`, `lint`, `audit`, `orders`, `billing` and `app`.
pub fn default_impls_multipackage() -> SerializedProgram {
    let mut db = baml_test_support::new_db();
    db.ensure_stdlib_sources();

    let validate = add_pkg(
        &mut db,
        "validate",
        SourceRootKind::Dependency,
        vec![],
        "main.baml",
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
        "main.baml",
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
        "main.baml",
        r#"
interface MyCheck {
    function check(self) -> bool throws never;
}
"#,
    );

    let orders = add_pkg(
        &mut db,
        "orders",
        SourceRootKind::Dependency,
        vec![("audit", audit)],
        "main.baml",
        r#"
class Order { id: string }
class CustomOrder {
    id: string,
    function check(self) -> bool throws never { self.id == "ok" }
}
class Invoice {
    id: string,
    implements audit.MyCheck {
        function check(self) -> bool throws never { self.id == "inv" }
    }
}
"#,
    );

    let billing = add_pkg(
        &mut db,
        "billing",
        SourceRootKind::Dependency,
        vec![("validate", validate)],
        "main.baml",
        r#"
class Money {
    cents: int,
    implements validate.Check {
        function check(self) -> validate.ValidationError[] throws never {
            [validate.ValidationError { message: `money-explicit:${self.cents}` }]
        }
    }
}
"#,
    );

    let app = add_pkg(
        &mut db,
        "app",
        SourceRootKind::Workspace,
        vec![
            ("orders", orders),
            ("billing", billing),
            ("validate", validate),
            ("lint", lint),
            ("audit", audit),
        ],
        "main.baml",
        r#"
function erased_validate(u: unknown) -> string throws never {
    u.upcast<validate.Check>().check()[0].message
}
function erased_lint(u: unknown) -> string throws never {
    u.upcast<lint.Check>().check()[0].text
}
function main_test() -> string throws never {
    let order = orders.Order { id: "o1" };
    let money = billing.Money { cents: 42 };
    let custom = orders.CustomOrder { id: "ok" };
    let inv = orders.Invoice { id: "inv" };

    let r1 = order.upcast<validate.Check>().check()[0].message;
    let r2 = order.upcast<lint.Check>().check()[0].text;
    let r3 = money.upcast<validate.Check>().check()[0].message;
    let r4 = validate.check_all(order)[0].message;
    let r5 = validate.check_all(money)[0].message;
    let r6 = orders.CustomOrder.check(custom);
    let r7 = custom.upcast<validate.Check>().check()[0].message;
    let r8 = inv.upcast<audit.MyCheck>().check();
    let r9 = inv.upcast<validate.Check>().check()[0].message;
    let r10 = erased_validate(order);
    let r11 = erased_validate(money);
    let r12 = erased_lint(money);
    `${r1}|${r2}|${r3}|${r4}|${r5}|${r6}|${r7}|${r8}|${r9}|${r10}|${r11}|${r12}`
}
"#,
    );

    serialize_world_and_drop_db(db, app)
}

/// BEP-105 world: `app` calls an `inline -> inline` chain through `lib_b` into
/// `lib_a`. The libraries' `//` comments are dropped unless `lib_comments`,
/// which moves `lib_a`'s `regular_origin` from line 4 to line 3.
pub fn inline_functions_multipackage(lib_comments: bool) -> SerializedProgram {
    let source = |src: &str| -> String {
        if lib_comments {
            return src.to_owned();
        }
        src.split_inclusive('\n')
            .filter(|line| !line.starts_with("//"))
            .collect::<String>()
            .replace("lib_a.baml:4:", "lib_a.baml:3:")
    };
    let mut db = baml_test_support::new_db();
    db.ensure_stdlib_sources();

    let lib_a = add_pkg(
        &mut db,
        "lib_a",
        SourceRootKind::Dependency,
        vec![],
        "lib_a.baml",
        &source(
            r#"
// Regular helper containing site tokens: MUST stay pinned to `lib_a` at BOTH -O0 and -O2!
function regular_origin() -> (string, string, reflect.Package) throws never {
    (`${__FILE__}:${__LINE__}:${__FUNCTION__}`, __PACKAGE_NAME__, reflect.Package.current())
}

function lib_a_pkg() -> reflect.Package throws never {
    reflect.Package.current()
}

// Private helper called by an exported `inline function`: works across packages.
function _format_site(tag: string, file: string, line: int, func: string, pkg_name: string, pkg: reflect.Package) -> (string, string, reflect.Package) throws never {
    (`${tag}|${file}:${line}|${func}`, pkg_name, pkg)
}

inline function leaf_site(tag: string) -> (string, string, reflect.Package) throws never {
    _format_site(tag, __FILE__, __LINE__, __FUNCTION__, __PACKAGE_NAME__, reflect.Package.current())
}
"#,
        ),
    );

    let lib_b = add_pkg(
        &mut db,
        "lib_b",
        SourceRootKind::Dependency,
        vec![("lib_a", lib_a)],
        "lib_b.baml",
        &source(
            r#"
// Cross-package `inline -> inline` wrapper: pre-flattened into `lib_b`'s `.bmeta`
// while keeping site tokens deferred until `app`'s call site!
inline function mid_site(tag: string) -> (string, string, reflect.Package) throws never {
    lib_a.leaf_site(tag)
}
"#,
        ),
    );

    let app = add_pkg(
        &mut db,
        "app",
        SourceRootKind::Workspace,
        vec![("lib_a", lib_a), ("lib_b", lib_b)],
        "app.baml",
        &source(
            r#"
function main_test() -> string throws never {
    let reg = lib_a.regular_origin();
    let expected_inline_line = __LINE__ + 1;
    let inl = lib_b.mid_site("HOP");
    let expected_inl = `HOP|app.baml:${expected_inline_line}|main_test`;
    assert.equal(inl.0, expected_inl);
    assert.equal(inl.1, "app");
    assert.equal(inl.1, __PACKAGE_NAME__);
    assert.equal(inl.2, reflect.Package.current());
    assert.equal(reg.0, "lib_a.baml:4:regular_origin");
    assert.equal(reg.1, "lib_a");
    assert.equal(reg.2, lib_a.lib_a_pkg());
    assert.is_true(reg.2 != reflect.Package.current());
    `${reg.0}@${reg.1}::${inl.0}@${inl.1}`
}
"#,
        ),
    );

    serialize_world_and_drop_db(db, app)
}

/// BEP-105 world: `app -> lib_b -> lib_a`, where `app` does not depend on
/// `lib_a` directly.
pub fn inline_functions_three_hop() -> SerializedProgram {
    let mut db = baml_test_support::new_db();
    db.ensure_stdlib_sources();

    let lib_a = add_pkg(
        &mut db,
        "lib_a",
        SourceRootKind::Dependency,
        vec![],
        "lib_a.baml",
        r#"
function _priv_tag(tag: string, file: string, line: int, func: string) -> string throws never {
    `${tag}@${file}:${line}#${func}`
}

inline function leaf_tag(tag: string) -> (string, string, reflect.Package) throws never {
    (_priv_tag(tag, __FILE__, __LINE__, __FUNCTION__), __PACKAGE_NAME__, reflect.Package.current())
}
"#,
    );

    let lib_b = add_pkg(
        &mut db,
        "lib_b",
        SourceRootKind::Dependency,
        vec![("lib_a", lib_a)],
        "lib_b.baml",
        r#"
inline function mid_tag(tag: string) -> (string, string, reflect.Package) throws never {
    lib_a.leaf_tag(tag)
}
"#,
    );

    // `app` depends ONLY on `lib_b` — NOT `lib_a`!
    let app = add_pkg(
        &mut db,
        "app",
        SourceRootKind::Workspace,
        vec![("lib_b", lib_b)],
        "app.baml",
        r#"
function main_test() -> string throws never {
    let expected_line = __LINE__ + 1;
    let res = lib_b.mid_tag("TRANSITIVE");
    assert.equal(res.0, `TRANSITIVE@app.baml:${expected_line}#main_test`);
    assert.equal(res.1, "app");
    assert.equal(res.2, reflect.Package.current());
    res.0
}
"#,
    );

    serialize_world_and_drop_db(db, app)
}
