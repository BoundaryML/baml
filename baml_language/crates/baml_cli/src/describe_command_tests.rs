//! Snapshot tests for `describe_command` rendering output.
//!
//! These tests exercise the real `write_description_with_options` and `write_listing`
//! functions to verify the exact CLI output format agents will see.

use std::path::Path;

use baml_db::{ProjectDatabase, baml_compiler2_hir};
use baml_ide::ResolvedTarget;

use crate::describe_command::{
    DescribeOptions, Lookup, Reach, Viewer, definition_line_range, dispatch, truncate_body,
    write_description_with_options, write_keyword, write_listing,
};

fn plain() -> crate::paint::Painter {
    crate::paint::Painter::new(false, false)
}

fn make_db(files: &[(&str, &str)]) -> ProjectDatabase {
    let root = Path::new("/test");
    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();
    let workspace = db
        .add_source_root(baml_db::SourceRootSpec::new(
            root.to_path_buf(),
            baml_db::SourceRootKind::Workspace,
        ))
        .unwrap_or_else(|e| unreachable!("workspace root must be addable: {e}"));
    for (path, content) in files {
        let full_path = root.join(path);
        db.add_or_update_file_in(workspace, &full_path, content)
            .unwrap();
    }
    db
}

fn package(db: &ProjectDatabase) -> baml_db::SourceRoot {
    db.workspace_root()
        .unwrap_or_else(|| unreachable!("`make_db` adds the workspace root"))
}

/// Capture `write_description_with_options` output as a String.
fn capture_description(
    db: &ProjectDatabase,
    desc: &baml_ide::SymbolDescription,
    budget: usize,
) -> String {
    capture_with(&plain(), db, desc, budget, DescribeOptions::default())
}

fn capture_with(
    painter: &crate::paint::Painter,
    db: &ProjectDatabase,
    desc: &baml_ide::SymbolDescription,
    budget: usize,
    options: DescribeOptions,
) -> String {
    let mut buf = Vec::new();
    let root = Path::new("/test");
    write_description_with_options(&mut buf, painter, db, desc, budget, root, options).unwrap();
    String::from_utf8(buf).unwrap()
}

fn truncation_budgets(output: &str) -> Vec<usize> {
    output
        .split("`--limit ")
        .skip(1)
        .map(|suffix| {
            suffix
                .split('`')
                .next()
                .expect("budget hint must have a closing backtick")
                .parse()
                .expect("budget hint must contain an integer")
        })
        .collect()
}

fn assert_reported_budget_is_minimum(
    db: &ProjectDatabase,
    desc: &baml_ide::SymbolDescription,
    probe_budget: usize,
) -> usize {
    let truncated = capture_description(db, desc, probe_budget);
    let hinted_budgets = truncation_budgets(&truncated);
    assert!(
        !hinted_budgets.is_empty(),
        "expected a budget hint:\n{truncated}"
    );

    let required = hinted_budgets[0];
    assert!(
        hinted_budgets.iter().all(|budget| *budget == required),
        "all truncation markers must report the same full-output budget: {hinted_budgets:?}\n{truncated}"
    );

    let previous = required
        .checked_sub(1)
        .expect("a truncated description must require a positive budget");
    let almost_full = capture_description(db, desc, previous);
    assert!(
        !truncation_budgets(&almost_full).is_empty(),
        "the reported budget must be minimal; budget {previous} unexpectedly rendered everything:\n{almost_full}"
    );

    let exactly_full = capture_description(db, desc, required);
    assert!(
        truncation_budgets(&exactly_full).is_empty(),
        "the reported budget must render the complete description:\n{exactly_full}"
    );

    required
}

fn capture_keyword(name: &str) -> String {
    let mut buf = Vec::new();
    write_keyword(&mut buf, &plain(), name).unwrap();
    String::from_utf8(buf).unwrap()
}

fn capture_listing(entries: &[baml_ide::ListingEntry]) -> String {
    let mut buf = Vec::new();
    write_listing(&mut buf, &plain(), entries, Path::new("/test")).unwrap();
    String::from_utf8(buf).unwrap()
}

fn simple_project() -> ProjectDatabase {
    make_db(&[
        (
            "types.baml",
            r#"
class Point {
    x: int
    y: int
}

enum Color {
    Red,
    Green,
    Blue,
}
"#,
        ),
        (
            "funcs.baml",
            r#"
/// Extract a point from text.
function ExtractPoint(text: string) -> Point {
    let result = Point { x: 0, y: 0 };
    return result;
}
"#,
        ),
    ])
}

fn deep_ns_project() -> ProjectDatabase {
    make_db(&[(
        "foo/bar/types.baml",
        r#"
class Baz {
    field: int
}
"#,
    )])
}

fn describe_via_dispatch(db: &ProjectDatabase, name: &str) -> String {
    let files = baml_compiler2_hir::compiler2_all_files(db);
    match dispatch(db, package(db), &files, name) {
        Some(ResolvedTarget::Keyword(ref kw)) => capture_keyword(kw),
        Some(ResolvedTarget::Package(pkg)) => {
            let entries =
                baml_ide::list_package_items(db, package(db), pkg, baml_ide::Internals::Hide);
            capture_listing(&entries)
        }
        Some(ResolvedTarget::Namespace {
            package: listed,
            ns_path,
        }) => {
            let entries = baml_ide::list_namespace_items(
                db,
                package(db),
                listed,
                &ns_path,
                baml_ide::Internals::Hide,
            )
            .unwrap_or_default();
            capture_listing(&entries)
        }
        Some(ResolvedTarget::Item(def)) => {
            if let Some(desc) = baml_ide::describe_by_definition(db, package(db), &files, def) {
                capture_description(db, &desc, 30)
            } else {
                format!("NO DESCRIPTION: {name}\n")
            }
        }
        Some(ResolvedTarget::Member {
            parent,
            member_name,
        }) => {
            let descs = baml_ide::describe_item_member(
                db,
                package(db),
                &files,
                parent,
                member_name.as_str(),
            );
            if descs.is_empty() {
                format!("NO DESCRIPTION: {name}\n")
            } else {
                descs
                    .iter()
                    .map(|desc| capture_description(db, desc, 30))
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        }
        None => {
            let descs = baml_ide::describe(db, package(db), &files, name);
            if descs.is_empty() {
                format!("NOT FOUND: {name}\n")
            } else {
                capture_description(db, &descs[0], 30)
            }
        }
    }
}

#[test]
fn dispatch_resolves_stdlib_class_with_no_user_files() {
    let db = make_db(&[]);
    let output = describe_via_dispatch(&db, "baml.String");
    assert!(
        output.contains("String"),
        "expected stdlib `String` description with no user files, got:\n{output}",
    );
    assert!(
        !output.starts_with("NOT FOUND"),
        "stdlib `String` should resolve in the default state, got:\n{output}",
    );
}

#[test]
fn dispatch_resolves_primitive_alias_with_no_user_files() {
    let db = make_db(&[]);
    let output = describe_via_dispatch(&db, "string");
    assert!(
        !output.starts_with("NOT FOUND") && !output.starts_with("NO DESCRIPTION"),
        "primitive alias `string` should resolve in the default state, got:\n{output}",
    );
}

fn multi_ns_project() -> ProjectDatabase {
    make_db(&[
        (
            "types.baml",
            r#"
class Point {
    x: int
    y: int
}
"#,
        ),
        (
            "llm/models.baml",
            r#"
class Config {
    model: string
    temperature: float
}

function LlmIdentity(input: string) -> string {
    return input;
}
"#,
        ),
    ])
}

#[test]
fn render_project_listing() {
    let db = multi_ns_project();
    let pkg_id = db.workspace_root().unwrap();
    let entries = baml_ide::list_package_items(
        &db,
        db.workspace_root().unwrap(),
        pkg_id,
        baml_ide::Internals::Hide,
    );
    let output = capture_listing(&entries);
    insta::assert_snapshot!(output);
}

#[test]
fn render_namespace_listing_llm() {
    let db = multi_ns_project();
    let pkg_id = db.workspace_root().unwrap();
    let ns_path = vec![baml_db::Name::new("llm")];
    let entries = baml_ide::list_namespace_items(
        &db,
        db.workspace_root().unwrap(),
        pkg_id,
        &ns_path,
        baml_ide::Internals::Hide,
    )
    .unwrap();
    let output = capture_listing(&entries);
    insta::assert_snapshot!(output);
}

#[test]
fn render_describe_class() {
    let db = simple_project();
    let files = baml_compiler2_hir::compiler2_all_files(&db);
    let descs = baml_ide::describe(&db, package(&db), &files, "Point");
    assert_eq!(descs.len(), 1);
    let output = capture_description(&db, &descs[0], 30);
    insta::assert_snapshot!(output);
}

#[test]
fn render_describe_enum() {
    let db = simple_project();
    let files = baml_compiler2_hir::compiler2_all_files(&db);
    let descs = baml_ide::describe(&db, package(&db), &files, "Color");
    assert_eq!(descs.len(), 1);
    let output = capture_description(&db, &descs[0], 30);
    insta::assert_snapshot!(output);
}

#[test]
fn render_describe_interface() {
    let db = make_db(&[(
        "interfaces.baml",
        r#"
interface Named {
    name: string
    function label(self) -> string
}

class Person {
    name: string
    implements Named {
        function label(self) -> string {
            return self.name
        }
    }
}
"#,
    )]);
    let files = baml_compiler2_hir::compiler2_all_files(&db);
    let descs = baml_ide::describe(&db, package(&db), &files, "Named");
    assert_eq!(descs.len(), 1);
    let output = capture_description(&db, &descs[0], 30);
    insta::assert_snapshot!(output);
}

fn interface_surface_project() -> ProjectDatabase {
    make_db(&[(
        "interfaces.baml",
        r#"
/// A thing with a name.
interface Named {
    type Output

    name: string,

    /// The display label.
    function label(self) -> string throws never

    /// Greets by label.
    ///
    /// Meant for demos.
    function greet(self) -> string throws never {
        let base = self.label();
        base
    }
}

class Person {
    name: string,
    implements Named {
        type Output = int
        function label(self) -> string {
            self.name
        }
    }
}

class Robot {
    name: string,
}

implement Named for Robot {
    type Output = string
    function label(self) -> string {
        "robot"
    }
}
"#,
    )])
}

fn describe_named(db: &ProjectDatabase) -> baml_ide::SymbolDescription {
    let files = baml_compiler2_hir::compiler2_all_files(db);
    let mut descs = baml_ide::describe(db, package(db), &files, "Named");
    assert_eq!(descs.len(), 1);
    descs.remove(0)
}

#[test]
fn render_describe_interface_full_surface() {
    let db = interface_surface_project();
    let output = capture_description(&db, &describe_named(&db), 30);
    insta::assert_snapshot!(output);
}

#[test]
fn a_tight_budget_keeps_every_interface_declaration() {
    let db = interface_surface_project();
    let output = capture_description(&db, &describe_named(&db), 8);

    for declaration in [
        "type Output;",
        "name: string,",
        "function label(self) -> string throws never",
        "function greet(self) -> string throws never { ... }",
    ] {
        assert!(
            output.contains(declaration),
            "expected the full enumeration at budget 8, missing `{declaration}`:\n{output}"
        );
    }
    assert!(output.contains("/// A thing with a name."));
    assert!(!output.contains("Meant for demos."));
    assert!(!output.contains("self.label()"));
    assert!(output.contains("[INFO] showing"));
}

#[test]
fn interface_docstrings_admit_in_priority_order_and_atomically() {
    let db = interface_surface_project();
    let output = capture_description(&db, &describe_named(&db), 9);

    assert!(output.contains("/// A thing with a name."));
    assert!(output.contains("/// The display label."));
    assert!(
        !output.contains("Greets by label."),
        "the defaulted method's docstring must be absent in FULL, not cut:\n{output}"
    );
    assert!(!output.contains("self.label()"));
}

#[test]
fn interface_budget_hint_is_minimal() {
    let db = interface_surface_project();
    assert_reported_budget_is_minimum(&db, &describe_named(&db), 8);
}

#[test]
fn render_describe_class_shows_associated_type_bindings() {
    let db = make_db(&[(
        "interfaces.baml",
        r#"
interface Decoder<Input> {
    type Output
    function decode(self, raw: Input) -> Self.Output
}

class IntDecoder {
    implements Decoder<string> {
        type Output = int
        function decode(self, raw: string) -> Self.Output {
            return 1
        }
    }
}
"#,
    )]);
    let files = baml_compiler2_hir::compiler2_all_files(&db);
    let descs = baml_ide::describe(&db, package(&db), &files, "IntDecoder");
    assert_eq!(descs.len(), 1);
    let output = capture_description(&db, &descs[0], 30);
    assert!(
        !output.contains("implements "),
        "the class block is fields-only; impls are the implementations section, got:\n{output}"
    );
    assert!(
        line_under(&output, "implement Decoder<string> for IntDecoder")
            .contains("type Output = int"),
        "an impl lists its associated-type bindings under its row, got:\n{output}"
    );
    assert!(
        output.contains("function decode"),
        "expected class describe to list the impl's methods under it, got:\n{output}"
    );
    insta::assert_snapshot!(output);
}

fn sole(mut descs: Vec<baml_ide::SymbolDescription>) -> baml_ide::SymbolDescription {
    assert_eq!(descs.len(), 1, "expected exactly one description");
    descs.remove(0)
}

fn line_under(listing: &str, row: &str) -> String {
    let mut lines = listing.lines();
    lines
        .find(|line| line.contains(row))
        .unwrap_or_else(|| panic!("no `{row}` row in:\n{listing}"));
    lines
        .next()
        .unwrap_or_else(|| panic!("nothing under `{row}` in:\n{listing}"))
        .to_string()
}

#[test]
fn render_describe_class_impl_method_drill_in() {
    let db = make_db(&[(
        "interfaces.baml",
        r#"
interface Decoder<Input> {
    type Output
    function decode(self, raw: Input) -> Self.Output
}

class IntDecoder {
    implements Decoder<string> {
        type Output = int
        function decode(self, raw: string) -> Self.Output {
            return 1
        }
    }
}
"#,
    )]);
    let files = baml_compiler2_hir::compiler2_all_files(&db);
    let pkg_id = db.workspace_root().unwrap();
    let pkg = baml_compiler2_hir::package::package_items(&db, pkg_id);
    let parent = pkg
        .lookup_type(&[], &baml_db::Name::new("IntDecoder"))
        .expect("IntDecoder resolves");
    let desc = sole(baml_ide::describe_item_member(
        &db,
        package(&db),
        &files,
        parent,
        "decode",
    ));
    let output = capture_description(&db, &desc, 30);
    assert!(
        output.contains("function decode"),
        "expected the method body, got:\n{output}"
    );
    insta::assert_snapshot!(output);
}

#[test]
fn render_describe_same_named_impl_methods_are_labeled_per_impl() {
    let db = make_db(&[
        (
            "scale.baml",
            r#"
interface Scale<By> {
    function scale(self, by: By) -> int throws never
}

class Meters {
    value: int
    implements Scale<int> {
        function scale(self, by: int) -> int throws never {
            return self.value * by
        }
    }
    implements Scale<float> {
        function scale(self, by: float) -> int throws never {
            return self.value
        }
    }
}
"#,
        ),
        (
            "extra.baml",
            r#"
implement Scale<string> for Meters {
    function scale(self, by: string) -> int throws never {
        return 0
    }
}
"#,
        ),
    ]);
    let files = baml_compiler2_hir::compiler2_all_files(&db);

    let descs = baml_ide::describe(&db, package(&db), &files, "Meters");
    assert_eq!(descs.len(), 1);
    let listing = capture_description(&db, &descs[0], 60);
    assert!(
        !listing.contains("methods:"),
        "an impl's methods are not the type's inherent methods, got:\n{listing}"
    );
    for (row, by) in [
        ("implement Scale<int> for Meters", "by: int"),
        ("implement Scale<float> for Meters", "by: float"),
        ("implement Scale<string> for Meters", "by: string"),
    ] {
        assert!(
            line_under(&listing, row).contains(&format!("function scale(self, {by})")),
            "the `{row}` impl lists its own `scale` under it, got:\n{listing}"
        );
    }
    assert!(
        listing.contains("implement<T> Concrete for T"),
        "a blanket impl spells its generic context, got:\n{listing}"
    );
    assert!(
        listing.contains("references (0):"),
        "an impl row's for-target mention must not double-report as a reference, got:\n\
         {listing}"
    );

    let pkg_id = db.workspace_root().unwrap();
    let pkg = baml_compiler2_hir::package::package_items(&db, pkg_id);
    let parent = pkg
        .lookup_type(&[], &baml_db::Name::new("Meters"))
        .expect("Meters resolves");
    let drill_ins = baml_ide::describe_item_member(&db, package(&db), &files, parent, "scale");
    assert_eq!(
        drill_ins.len(),
        3,
        "one description per impl providing `scale`"
    );
    let labels: Vec<Option<&str>> = drill_ins.iter().map(|d| d.kind.implements()).collect();
    assert_eq!(
        labels,
        [
            Some("Scale<string>"),
            Some("Scale<int>"),
            Some("Scale<float>")
        ]
    );
    let cross_file = &drill_ins[0];
    assert!(
        cross_file.file_path.ends_with("extra.baml") && cross_file.full_body.contains("return 0"),
        "the drill-in must read the method from its own file, got {} with body:\n{}",
        cross_file.file_path,
        cross_file.full_body
    );
    let output = drill_ins
        .iter()
        .map(|desc| capture_description(&db, desc, 30))
        .collect::<Vec<_>>()
        .join("\n");
    insta::assert_snapshot!(format!("{listing}\n---\n{output}"));
}

#[test]
fn render_describe_enum_impl_surface() {
    let db = make_db(&[
        (
            "color.baml",
            r#"
enum Color { Red  Green }

interface Named {
    function label(self) -> string throws never
}
"#,
        ),
        (
            "extra.baml",
            r#"
implement Named for Color {
    function label(self) -> string throws never {
        return "color"
    }
}
"#,
        ),
    ]);
    let files = baml_compiler2_hir::compiler2_all_files(&db);

    let descs = baml_ide::describe(&db, package(&db), &files, "Color");
    assert_eq!(descs.len(), 1);
    let listing = capture_description(&db, &descs[0], 60);
    assert!(
        line_under(&listing, "implement Named for Color").contains("function label(self)")
            && listing.contains("implement<T> Concrete for T"),
        "an enum lists its impls with their methods like a class, got:\n{listing}"
    );

    let pkg_id = db.workspace_root().unwrap();
    let pkg = baml_compiler2_hir::package::package_items(&db, pkg_id);
    let parent = pkg
        .lookup_type(&[], &baml_db::Name::new("Color"))
        .expect("Color resolves");
    let drill_in = sole(baml_ide::describe_item_member(
        &db,
        package(&db),
        &files,
        parent,
        "label",
    ));
    assert_eq!(drill_in.kind.implements(), Some("Named"));
    assert_eq!(
        drill_in.kind.container().map(|c| c.name.as_str()),
        Some("Color")
    );
    let output = capture_description(&db, &drill_in, 30);
    insta::assert_snapshot!(format!("{listing}\n---\n{output}"));
}

#[test]
fn render_describe_function_with_docstring() {
    let db = simple_project();
    let files = baml_compiler2_hir::compiler2_all_files(&db);
    let descs = baml_ide::describe(&db, package(&db), &files, "ExtractPoint");
    assert_eq!(descs.len(), 1);
    let output = capture_description(&db, &descs[0], 30);
    insta::assert_snapshot!(output);
}

#[test]
fn render_describe_ns_item() {
    let db = multi_ns_project();
    let pkg_id = db.workspace_root().unwrap();
    let pkg = baml_compiler2_hir::package::package_items(&db, pkg_id);

    let ns_path = vec![baml_db::Name::new("llm")];
    let item_name = baml_db::Name::new("Config");
    let def = pkg.lookup_type(&ns_path, &item_name).unwrap();

    let files = baml_compiler2_hir::compiler2_all_files(&db);
    let desc = baml_ide::describe_by_definition(&db, package(&db), &files, def).unwrap();
    let output = capture_description(&db, &desc, 30);
    insta::assert_snapshot!(output);
}

#[test]
fn render_builtin_package_listing() {
    let db = simple_project();
    let pkg_id = baml_compiler2_hir::package::lang_roots(&db)
        .get(baml_db::LangPackage::Baml)
        .unwrap();
    let entries = baml_ide::list_package_items(
        &db,
        db.workspace_root().unwrap(),
        pkg_id,
        baml_ide::Internals::Hide,
    );
    assert!(!entries.is_empty());
    let output = capture_listing(&entries);
    let listed_names: Vec<&str> = output
        .lines()
        .filter_map(|line| line.split_whitespace().nth(1))
        .collect();
    assert!(
        listed_names.contains(&"baml.iter.Range"),
        "expected builtin listing to include package-qualified names, got:\n{output}"
    );
    assert!(
        !listed_names.contains(&"iter.Range"),
        "builtin listing should not emit unqualified names that cannot be described directly, got:\n{output}"
    );
    insta::assert_snapshot!(output);
}

#[test]
fn render_builtin_namespace_env() {
    let db = simple_project();
    let pkg_id = baml_compiler2_hir::package::lang_roots(&db)
        .get(baml_db::LangPackage::Baml)
        .unwrap();
    let ns_path = vec![baml_db::Name::new("env")];
    let entries = baml_ide::list_namespace_items(
        &db,
        db.workspace_root().unwrap(),
        pkg_id,
        &ns_path,
        baml_ide::Internals::Hide,
    )
    .unwrap();
    assert!(!entries.is_empty());
    let output = capture_listing(&entries);
    insta::assert_snapshot!(output);
}

#[test]
fn render_reflect_package_listing() {
    let db = simple_project();
    let output = describe_via_dispatch(&db, "reflect");
    assert!(output.contains("reflect.Type"), "{output}");
    assert!(output.contains("reflect.Package"), "{output}");
    assert!(!output.contains("baml.reflect"), "{output}");
    insta::assert_snapshot!(output);
}

#[test]
fn describe_reflect_type_and_intrinsic() {
    let db = simple_project();
    let type_output = describe_via_dispatch(&db, "reflect.Type");
    assert!(type_output.contains("class Type"), "{type_output}");
    let intrinsic_output = describe_via_dispatch(&db, "reflect.Type.of");
    assert!(
        intrinsic_output.contains("function of<T>() -> reflect.Type"),
        "{intrinsic_output}"
    );
}

#[test]
fn describe_builtin_method_signature_is_spelled_from_the_viewer() {
    let db = simple_project();
    let output = describe_via_dispatch(&db, "baml.http._ResponseBody.text");
    assert!(output.contains("baml.errors.Io"), "{output}");
    assert!(output.contains("baml.errors.Timeout"), "{output}");
    assert!(!output.contains("root."), "{output}");
}

#[test]
fn render_builtin_namespace_ai_internal() {
    let db = simple_project();
    let pkg_id = baml_compiler2_hir::package::lang_roots(&db)
        .get(baml_db::LangPackage::Ai)
        .unwrap();
    let ns_path = vec![baml_db::Name::new("internal")];
    let entries = baml_ide::list_namespace_items(
        &db,
        db.workspace_root().unwrap(),
        pkg_id,
        &ns_path,
        baml_ide::Internals::Hide,
    )
    .unwrap();
    assert!(!entries.is_empty());
    let output = capture_listing(&entries);
    insta::assert_snapshot!(output);
}

#[test]
fn render_testing_package_listing() {
    let db = simple_project();
    let pkg_id = baml_compiler2_hir::package::lang_roots(&db)
        .get(baml_db::LangPackage::Testing)
        .unwrap();
    let entries = baml_ide::list_package_items(
        &db,
        db.workspace_root().unwrap(),
        pkg_id,
        baml_ide::Internals::Hide,
    );
    assert!(!entries.is_empty());
    let output = capture_listing(&entries);
    insta::assert_snapshot!(output);
}

#[test]
fn render_assert_package_listing() {
    let db = simple_project();
    let pkg_id = baml_compiler2_hir::package::lang_roots(&db)
        .get(baml_db::LangPackage::Assert)
        .unwrap();
    let entries = baml_ide::list_package_items(
        &db,
        db.workspace_root().unwrap(),
        pkg_id,
        baml_ide::Internals::Hide,
    );
    assert!(!entries.is_empty());
    let output = capture_listing(&entries);
    insta::assert_snapshot!(output);
}

#[test]
fn render_describe_builtin_string() {
    let db = simple_project();
    let files = baml_compiler2_hir::compiler2_all_files(&db);
    let descs = baml_ide::describe(&db, package(&db), &files, "String");
    assert_eq!(descs.len(), 1);
    let output = capture_description(&db, &descs[0], 30);
    insta::assert_snapshot!(output);
}

#[test]
fn render_describe_builtin_deep_copy() {
    let db = simple_project();
    let files = baml_compiler2_hir::compiler2_all_files(&db);
    let descs = baml_ide::describe(&db, package(&db), &files, "deep_copy");
    assert_eq!(descs.len(), 1);
    let output = capture_description(&db, &descs[0], 30);
    insta::assert_snapshot!(output);
}

#[test]
fn render_describe_log_info_builtin() {
    let db = simple_project();
    let output = describe_via_dispatch(&db, "log.info");
    insta::assert_snapshot!(output);
}

#[test]
fn render_describe_builtin_item_by_definition() {
    let db = simple_project();
    let pkg_id = baml_compiler2_hir::package::lang_roots(&db)
        .get(baml_db::LangPackage::Baml)
        .unwrap();
    let pkg = baml_compiler2_hir::package::package_items(&db, pkg_id);

    let root_ns: Vec<baml_db::Name> = vec![];
    let item_name = baml_db::Name::new("String");
    let def = pkg.lookup_type(&root_ns, &item_name).unwrap();

    let files = baml_compiler2_hir::compiler2_all_files(&db);
    let desc = baml_ide::describe_by_definition(&db, package(&db), &files, def).unwrap();
    let output = capture_description(&db, &desc, 30);
    insta::assert_snapshot!(output);
}

#[test]
fn user_package_reaches_the_builtin_packages_by_name() {
    let db = simple_project();
    let names: Vec<&str> = package(&db)
        .dependencies(&db)
        .iter()
        .map(|dependency| dependency.name.as_str())
        .collect();
    let has = |name: &str| names.contains(&name);
    assert!(has("baml"), "expected 'baml' in {names:?}");
    assert!(has("testing"), "expected 'testing' in {names:?}");
    assert!(has("assert"), "expected 'assert' in {names:?}");
    assert!(!has("user"), "should not contain 'user'");
}

#[test]
fn render_describe_member_field() {
    let db = simple_project();
    let pkg_id = db.workspace_root().unwrap();
    let pkg = baml_compiler2_hir::package::package_items(&db, pkg_id);

    let root_ns: Vec<baml_db::Name> = vec![];
    let item_name = baml_db::Name::new("Point");
    let def = pkg.lookup_type(&root_ns, &item_name).unwrap();

    let files = baml_compiler2_hir::compiler2_all_files(&db);
    let desc = sole(baml_ide::describe_item_member(
        &db,
        package(&db),
        &files,
        def,
        "x",
    ));
    let output = capture_description(&db, &desc, 30);
    insta::assert_snapshot!(output);
}

#[test]
fn render_describe_ns_member() {
    let db = multi_ns_project();
    let pkg_id = db.workspace_root().unwrap();
    let pkg = baml_compiler2_hir::package::package_items(&db, pkg_id);

    let ns_path = vec![baml_db::Name::new("llm")];
    let item_name = baml_db::Name::new("Config");
    let def = pkg.lookup_type(&ns_path, &item_name).unwrap();

    let files = baml_compiler2_hir::compiler2_all_files(&db);
    let desc = sole(baml_ide::describe_item_member(
        &db,
        package(&db),
        &files,
        def,
        "model",
    ));
    let output = capture_description(&db, &desc, 30);
    insta::assert_snapshot!(output);
}

#[test]
fn deep_namespace_listing_produces_dotted_fqn() {
    let db = deep_ns_project();
    let pkg_id = db.workspace_root().unwrap();
    let entries = baml_ide::list_package_items(
        &db,
        db.workspace_root().unwrap(),
        pkg_id,
        baml_ide::Internals::Hide,
    );
    let output = capture_listing(&entries);
    insta::assert_snapshot!(output);
}

#[test]
fn deep_namespace_primitive_lookup_works() {
    let db = deep_ns_project();
    let pkg_id = db.workspace_root().unwrap();
    let pkg = baml_compiler2_hir::package::package_items(&db, pkg_id);

    let full_ns = vec![baml_db::Name::new("foo"), baml_db::Name::new("bar")];
    let item_name = baml_db::Name::new("Baz");
    let def = pkg.lookup_type(&full_ns, &item_name);
    assert!(def.is_some(), "deep namespace lookup should work");

    let single_ns = vec![baml_db::Name::new("foo")];
    let def_single = pkg.lookup_type(&single_ns, &baml_db::Name::new("bar"));
    assert!(
        def_single.is_none(),
        "looking up `foo`-namespaced `bar` should fail since `foo` isn't a leaf namespace"
    );
}

#[test]
fn fixed_describe_deep_namespace_listing() {
    let db = deep_ns_project();
    let output = describe_via_dispatch(&db, "foo.bar");
    insta::assert_snapshot!(output);
}

#[test]
fn fixed_describe_deep_namespace_item() {
    let db = deep_ns_project();
    let output = describe_via_dispatch(&db, "foo.bar.Baz");
    insta::assert_snapshot!(output);
}

#[test]
fn fixed_describe_deep_namespace_member() {
    let db = deep_ns_project();
    let output = describe_via_dispatch(&db, "foo.bar.Baz.field");
    insta::assert_snapshot!(output);
}

#[test]
fn control_describe_shallow_namespace_item_works() {
    let db = multi_ns_project();
    let output = describe_via_dispatch(&db, "llm.Config");
    insta::assert_snapshot!(output);
}

fn suggest_similar(
    db: &ProjectDatabase,
    root: baml_db::SourceRoot,
    name: &str,
    limit: usize,
) -> Vec<String> {
    let files = baml_compiler2_hir::compiler2_all_files(db);
    let viewers = [Viewer {
        root,
        name: String::new(),
    }];
    let lookup = Lookup {
        db,
        files: &files,
        members: &viewers,
        viewers: &viewers,
        reach: Reach::Package,
    };
    let suggestions = lookup.suggestions(name, limit);
    suggestions.into_iter().map(|(path, _)| path).collect()
}

#[test]
fn suggest_typo_in_item_name() {
    let db = multi_ns_project();
    let suggestions = suggest_similar(&db, package(&db), "Confg", 5);
    assert!(
        suggestions.iter().any(|s| s == "llm.Config"),
        "expected `llm.Config` suggestion for typo `Confg`, got {suggestions:?}",
    );
}

/// Someone who does not know the namespace types only the last segment.
#[test]
fn suggest_typo_in_the_last_segment_of_a_deep_path() {
    let db = make_db(&[("shapes/deep/polygon.baml", "class Polygon { sides: int }")]);
    let suggestions = suggest_similar(&db, package(&db), "Polygn", 5);
    assert_eq!(suggestions[0], "shapes.deep.Polygon", "{suggestions:?}");
}

#[test]
fn suggest_typo_in_namespace() {
    let db = multi_ns_project();
    let suggestions = suggest_similar(&db, package(&db), "llmm", 5);
    assert!(
        suggestions.iter().any(|s| s == "llm"),
        "expected `llm` suggestion for typo `llmm`, got {suggestions:?}",
    );
}

#[test]
fn suggest_substring_of_symbol() {
    let db = simple_project();
    let suggestions = suggest_similar(&db, package(&db), "Extract", 5);
    assert!(
        suggestions.iter().any(|s| s == "ExtractPoint"),
        "expected `ExtractPoint` suggestion for substring `Extract`, got {suggestions:?}",
    );
}

#[test]
fn suggest_typo_in_builtin_namespace() {
    let db = simple_project();
    let suggestions = suggest_similar(&db, package(&db), "baml.evn", 5);
    assert!(
        suggestions.iter().any(|s| s == "baml.env"),
        "expected `baml.env` suggestion for typo `baml.evn`, got {suggestions:?}",
    );
}

#[test]
fn suggest_unrelated_input_returns_few_or_no_results() {
    let db = simple_project();
    let suggestions = suggest_similar(&db, package(&db), "qzqzqzqzqz", 5);
    assert!(
        suggestions.is_empty(),
        "expected no suggestions for garbage input, got {suggestions:?}",
    );
}

#[test]
fn suggest_is_case_insensitive() {
    let db = simple_project();
    let suggestions = suggest_similar(&db, package(&db), "extractpoint", 5);
    assert!(
        suggestions.iter().any(|s| s == "ExtractPoint"),
        "expected `ExtractPoint` for lowercase `extractpoint`, got {suggestions:?}",
    );

    let suggestions = suggest_similar(&db, package(&db), "POINT", 5);
    assert!(
        suggestions.iter().any(|s| s == "Point"),
        "expected `Point` for uppercase `POINT`, got {suggestions:?}",
    );
}

fn methods_project() -> ProjectDatabase {
    make_db(&[(
        "methods.baml",
        r#"
class User {
    name: string
    age: int

    function Greet(self) -> string {
        "Hello"
    }

    function IsAdult(self) -> bool {
        self.age >= 18
    }
}

class Counter {
    count: int

    function increment(self) -> Counter {
        Counter { count: self.count + 1 }
    }

    function make() -> Counter {
        Counter { count: 0 }
    }
}

class WrapperMarker {
    reason: string
}

class Wrapper<T> {
    value: T

    function get_value(self) -> T {
        self.value
    }

    function get_or_marker(self) -> T | WrapperMarker {
        self.value
    }
}
"#,
    )])
}

#[test]
fn render_describe_class_with_methods() {
    let db = methods_project();
    let files = baml_compiler2_hir::compiler2_all_files(&db);
    let descs = baml_ide::describe(&db, package(&db), &files, "User");
    assert_eq!(descs.len(), 1);
    insta::assert_snapshot!(capture_description(&db, &descs[0], 30));
}

#[test]
fn render_describe_class_with_static_methods() {
    let db = methods_project();
    let files = baml_compiler2_hir::compiler2_all_files(&db);
    let descs = baml_ide::describe(&db, package(&db), &files, "Counter");
    assert_eq!(descs.len(), 1);
    let output = capture_description(&db, &descs[0], 30);
    assert!(output.contains("methods:"));
    assert!(output.contains("static_methods:"));
    insta::assert_snapshot!(output);
}

#[test]
fn render_describe_generic_class_with_methods() {
    let db = methods_project();
    let files = baml_compiler2_hir::compiler2_all_files(&db);
    let descs = baml_ide::describe(&db, package(&db), &files, "Wrapper");
    assert_eq!(descs.len(), 1);
    insta::assert_snapshot!(capture_description(&db, &descs[0], 30));
}

#[test]
fn render_describe_alias_string() {
    let db = simple_project();
    insta::assert_snapshot!(describe_via_dispatch(&db, "string"));
}

#[test]
fn dispatch_lowercase_aliases_resolve_to_items() {
    let db = simple_project();
    let files = baml_compiler2_hir::compiler2_all_files(&db);
    for alias in ["string", "int", "bigint", "float", "bool", "image", "json"] {
        assert!(
            matches!(
                dispatch(&db, package(&db), &files, alias),
                Some(ResolvedTarget::Item(_))
            ),
            "alias `{alias}` should resolve to a builtin class item"
        );
    }
}

#[test]
fn describe_preserves_comment_like_lines_inside_strings() {
    let db = make_db(&[(
        "prompt.baml",
        r##"
function PromptFn() -> string {
    // a real comment that must be stripped
    `
// not a comment — this is prompt content
keep this line
`
}
"##,
    )]);
    let files = baml_compiler2_hir::compiler2_all_files(&db);
    let descs = baml_ide::describe(&db, package(&db), &files, "PromptFn");
    assert_eq!(descs.len(), 1);
    let output = capture_description(&db, &descs[0], 30);

    assert!(
        !output.contains("a real comment that must be stripped"),
        "real `//` comment should be stripped:\n{output}"
    );
    assert!(
        output.contains("not a comment — this is prompt content")
            && output.contains("keep this line"),
        "comment-like lines inside a block string must be preserved:\n{output}"
    );
}

#[test]
fn describe_user_method_drill_in_shows_body() {
    let db = methods_project();
    let output = describe_via_dispatch(&db, "User.Greet");
    assert!(
        output.contains("function Greet(self) -> string"),
        "expected method signature:\n{output}"
    );
    assert!(
        output.contains("\"Hello\""),
        "drill-in should show the method body:\n{output}"
    );
    assert!(
        output.contains("container:") && output.contains("User"),
        "owning class should be the container:\n{output}"
    );
    insta::assert_snapshot!(output);
}

#[test]
fn describe_builtin_method_drill_in_via_alias() {
    let db = simple_project();
    let output = describe_via_dispatch(&db, "string.length");
    assert!(
        output.contains("function length(self) -> int"),
        "expected resolved builtin method signature:\n{output}"
    );
    assert!(
        !output.starts_with("NOT FOUND") && !output.starts_with("NO DESCRIPTION"),
        "`string.length` should resolve via the alias:\n{output}"
    );
}

#[test]
fn describe_builtin_method_drill_in_via_class_name() {
    let db = simple_project();

    let cases = [
        (
            "Array.reduce",
            "function reduce<A, E>(self, reducer: (A, T) -> A throws E, initial: A) -> A throws E",
        ),
        (
            "String.split",
            "function split(self, delimiter: string) -> string[] throws never",
        ),
        (
            "Map.get",
            "function get(self, key: K) -> V | null throws never",
        ),
    ];

    for (name, expected_signature) in cases {
        let output = describe_via_dispatch(&db, name);
        assert!(
            output.contains(expected_signature),
            "expected resolved builtin method signature for `{name}`:\n{output}",
        );
        assert!(
            !output.starts_with("NOT FOUND") && !output.starts_with("NO DESCRIPTION"),
            "`{name}` should resolve via the unqualified builtin class name:\n{output}",
        );
    }
}

#[test]
fn describe_user_defined_class_method_takes_precedence_over_builtin_fallback() {
    let db = make_db(&[(
        "shadow_builtin.baml",
        r#"
/// A user-defined class that intentionally shares a builtin class name.
class Array {
    value: string

    /// Return a user-defined reduction marker.
    function reduce(self) -> string {
        "user reduce"
    }
}
"#,
    )]);

    let output = describe_via_dispatch(&db, "Array.reduce");
    assert!(
        output.contains("function reduce(self) -> string"),
        "expected user-defined method signature:\n{output}",
    );
    assert!(
        output.contains("\"user reduce\""),
        "user-defined method body should be rendered:\n{output}",
    );
    assert!(
        !output.contains("reducer: (A, T) -> A throws E"),
        "builtin `Array.reduce` must not shadow the user-defined class method:\n{output}",
    );
}

#[test]
fn definition_line_range_trims_leading_trivia_and_trailing_ws() {
    let text = "\n/// doc\n// note\nclass Foo {\n  x: int\n}\n";
    let (start, end) = definition_line_range(text, 0, text.len());
    assert_eq!((start, end), (4, 6), "start at `class`, end at `}}`");
}

#[test]
fn definition_line_range_comment_only_span_does_not_reverse() {
    let text = "// just a comment\n// another\n";
    let (start, end) = definition_line_range(text, 0, text.len());
    assert!(start <= end, "range must not reverse: {start}-{end}");
}

#[test]
fn render_describe_methods_respect_budget() {
    let db = simple_project();
    let files = baml_compiler2_hir::compiler2_all_files(&db);
    let descs = baml_ide::describe(&db, package(&db), &files, "String");
    assert_eq!(descs.len(), 1);

    let tight = capture_description(&db, &descs[0], 5);
    let full = capture_description(&db, &descs[0], 1000);

    for needle in [
        "methods:",
        "static_methods:",
        "more lines (re-run with a higher `--limit` to see more; use `--limit ",
    ] {
        assert!(
            tight.contains(needle),
            "`{needle}` missing from describe output under budget 5:\n{tight}"
        );
    }

    let tight_lines = tight.lines().count();
    let full_lines = full.lines().count();
    assert!(
        tight_lines < full_lines / 2 && tight_lines <= 5 + 20,
        "budget 5 should bound output well below the full {full_lines} lines, got {tight_lines}:\n{tight}"
    );

    for needle in [
        "function to_upper_case(self) -> string",
        "static_methods:",
        "function from_code_points(unicode: int[]) -> string",
    ] {
        assert!(
            full.contains(needle),
            "`{needle}` missing from describe output under budget 1000:\n{full}"
        );
    }
    assert!(
        !full.contains("re-run with a higher `--limit`"),
        "no elision marker expected at budget 1000:\n{full}"
    );
    assert!(
        !tight.contains("function to_upper_case(self) -> string"),
        "late methods should be elided under budget 5:\n{tight}"
    );
    assert!(
        full.contains("function to_upper_case(self) -> string")
            && full.contains("function from_code_points(unicode: int[]) -> string"),
        "generous budgets should still show full method details:\n{full}"
    );

    // A characterization value: it tracks `baml.String`'s rendered size, so a
    // stdlib surface change moves it (the class `implementations` section —
    // every impl the class falls under, rustdoc parity — is part of it). What
    // the test pins is the *property* the helper checks — the hinted budget
    // is minimal and renders everything.
    assert_eq!(assert_reported_budget_is_minimum(&db, &descs[0], 5), 132);
}

#[test]
fn render_describe_budget_hint_covers_dependencies_and_references() {
    let db = simple_project();
    let files = baml_compiler2_hir::compiler2_all_files(&db);
    let point = baml_ide::describe(&db, package(&db), &files, "Point");
    assert_eq!(point.len(), 1);
    assert_reported_budget_is_minimum(&db, &point[0], 0);

    let db = methods_project();
    let files = baml_compiler2_hir::compiler2_all_files(&db);
    let wrapper = baml_ide::describe(&db, package(&db), &files, "Wrapper");
    assert_eq!(wrapper.len(), 1);
    assert_reported_budget_is_minimum(&db, &wrapper[0], 0);
}

#[test]
fn render_describe_fields_only_body_fits_tight_budget() {
    let db = methods_project();
    let files = baml_compiler2_hir::compiler2_all_files(&db);
    let descs = baml_ide::describe(&db, package(&db), &files, "User");
    assert_eq!(descs.len(), 1);

    let tight = capture_description(&db, &descs[0], 5);
    let full = capture_description(&db, &descs[0], 1000);
    assert!(
        !tight.contains("[INFO] showing"),
        "fields-only body must not truncate at budget 5:\n{tight}"
    );
    let body_part = |s: &str| s[..s.find("\nmethods:").expect("methods section")].to_string();
    assert_eq!(body_part(&tight), body_part(&full));
    assert!(
        tight.contains("more lines (re-run with a higher `--limit` to see more; use `--limit "),
        "methods exceeding the tight budget must be elided with a marker:\n{tight}"
    );
    for needle in ["class User {", "    name: string,", "    age: int,", "}"] {
        assert!(
            tight.contains(needle),
            "`{needle}` missing from fields-only body under budget 5:\n{tight}"
        );
    }
    assert!(
        tight.contains("methods:\n  … 2 more lines"),
        "methods should be summarized after the tight body budget is spent:\n{tight}"
    );
    assert!(
        full.contains("function Greet(self) -> string")
            && full.contains("function IsAdult(self) -> bool"),
        "generous budgets should still show full methods:\n{full}"
    );
}

/// A limit that cuts the body cuts it at the same lines with and without color.
#[test]
fn color_does_not_change_which_body_lines_are_shown() {
    let mut text = String::from("function long_fn(x: int) -> int {\n    let a0 = x;\n");
    for i in 1..20 {
        text.push_str(&format!("    let a{i} = a{} + {i};\n", i - 1));
    }
    text.push_str("    a19\n}\n");
    let db = make_db(&[("long.baml", &text)]);
    let files = baml_compiler2_hir::compiler2_all_files(&db);
    let desc = sole(baml_ide::describe(&db, package(&db), &files, "long_fn"));
    let colored = crate::paint::Painter::new(true, false);
    for budget in 1..30 {
        let plain = capture_description(&db, &desc, budget);
        let styled = capture_with(&colored, &db, &desc, budget, DescribeOptions::default());
        assert!(styled.contains('\x1b'), "{styled}");
        assert_eq!(console::strip_ansi_codes(&styled), plain, "budget {budget}");
    }
    // The room is used, and below that only the signature shows.
    assert!(capture_description(&db, &desc, 3).contains("function long_fn(x: int) -> int"));
    assert!(capture_description(&db, &desc, 6).contains("showing 5 of 23 lines"));
}

/// `//#` blocks survive a cut in colored lines too, and no gap is silent.
#[test]
fn truncated_bodies_keep_annotated_blocks_and_mark_every_gap() {
    let body = [
        "function f() -> int {",
        "    let a = 1;",
        "    let b = 2;",
        "    \x1b[2m//# important\x1b[0m",
        "    let c = 3;",
        "",
        "    let d = 4;",
        "}",
    ];
    assert_eq!(
        truncate_body(&body, 5),
        [
            body[0],
            "    [... skipped 2 lines ...]",
            body[3],
            body[4],
            "[... skipped 3 lines ...]",
        ]
    );
}

/// The signature shows however long the docs above it are.
#[test]
fn truncated_bodies_keep_the_declaration_under_long_docs() {
    let mut body = vec!["/// Docs."; 20];
    body.extend(["function f() -> int {", "    1", "}"]);
    assert_eq!(
        truncate_body(&body, 5),
        [
            body[0],
            "[... skipped 19 lines ...]",
            body[20],
            body[21],
            body[22]
        ]
    );
}

#[test]
fn render_describe_no_hint_when_full() {
    let db = simple_project();
    let files = baml_compiler2_hir::compiler2_all_files(&db);
    let descs = baml_ide::describe(&db, package(&db), &files, "Point");
    assert_eq!(descs.len(), 1);
    let output = capture_description(&db, &descs[0], 30);
    assert!(
        !output.contains("[INFO]"),
        "should not have [INFO] hint when output is not truncated:\n{output}"
    );
}

#[test]
fn suggest_respects_limit() {
    let db = multi_ns_project();
    let suggestions = suggest_similar(&db, package(&db), "n", 3);
    assert!(
        suggestions.len() <= 3,
        "got {} suggestions, expected ≤ 3",
        suggestions.len()
    );
}

#[test]
fn render_keyword_class() {
    let output = capture_keyword("class");
    insta::assert_snapshot!(output);
}

#[test]
fn render_keyword_bridge() {
    let output = capture_keyword("bridge");
    insta::assert_snapshot!(output);
}

#[test]
fn render_keyword_if() {
    let output = capture_keyword("if");
    insta::assert_snapshot!(output);
}

#[test]
fn render_keyword_test() {
    let output = capture_keyword("test");
    insta::assert_snapshot!(output);
}

#[test]
fn render_keyword_testset() {
    let output = capture_keyword("testset");
    insta::assert_snapshot!(output);
}

#[test]
fn render_keyword_spawn() {
    let output = capture_keyword("spawn");
    insta::assert_snapshot!(output);
}

#[test]
fn render_keyword_defer() {
    let output = capture_keyword("defer");
    insta::assert_snapshot!(output);
}

#[test]
fn render_keyword_cleanup() {
    let output = capture_keyword("cleanup");
    insta::assert_snapshot!(output);
}

#[test]
fn render_keyword_baml_sdk() {
    let output = capture_keyword("baml_sdk");
    insta::assert_snapshot!(output);
}

#[test]
fn render_keyword_python() {
    let output = capture_keyword("python");
    insta::assert_snapshot!(output);
}

#[test]
fn render_keyword_typescript() {
    let output = capture_keyword("typescript");
    insta::assert_snapshot!(output);
}

#[test]
fn render_keyword_patterns() {
    let output = capture_keyword("patterns");
    insta::assert_snapshot!(output);
}

#[test]
fn dispatch_defer_and_cleanup_resolve_to_keyword() {
    let db = simple_project();
    let files = baml_compiler2_hir::compiler2_all_files(&db);
    for name in ["defer", "cleanup"] {
        assert!(
            matches!(
                dispatch(&db, package(&db), &files, name),
                Some(ResolvedTarget::Keyword(_))
            ),
            "`{name}` should resolve to a keyword topic, not fall through to 'No symbol found'"
        );
    }
}

#[test]
fn dispatch_language_topic_resolves_to_keyword() {
    let db = simple_project();
    let files = baml_compiler2_hir::compiler2_all_files(&db);
    for name in ["python", "typescript", "baml_sdk", "patterns", "pattern"] {
        assert!(
            matches!(
                dispatch(&db, package(&db), &files, name),
                Some(ResolvedTarget::Keyword(_))
            ),
            "`{name}` should resolve to a keyword topic"
        );
    }
}

#[test]
fn dispatch_schema_attributes_and_intrinsic_types_resolve_to_topics() {
    let db = simple_project();
    let files = baml_compiler2_hir::compiler2_all_files(&db);
    for name in ["alias", "description", "skip", "void", "never", "unknown"] {
        assert!(
            matches!(
                dispatch(&db, package(&db), &files, name),
                Some(ResolvedTarget::Keyword(_))
            ),
            "`baml describe {name}` should resolve to a shared language topic"
        );
    }
}

#[test]
fn render_schema_attribute_topic() {
    let output = capture_keyword("alias");
    assert!(output.contains("Overrides the prompt and parsed name"));
    assert!(output.contains(r#"@sap.Alias(name = "...")"#));
}

#[test]
fn render_keyword_interface() {
    let output = capture_keyword("interface");
    insta::assert_snapshot!(output);
}

#[test]
fn render_keyword_interfaces() {
    let output = capture_keyword("interfaces");
    insta::assert_snapshot!(output);
}

#[test]
fn render_keyword_implements() {
    let output = capture_keyword("implements");
    insta::assert_snapshot!(output);
}

#[test]
fn render_keyword_method() {
    let output = capture_keyword("method");
    insta::assert_snapshot!(output);
}

#[test]
fn render_keyword_field() {
    let output = capture_keyword("field");
    insta::assert_snapshot!(output);
}

#[test]
fn render_keyword_blanket() {
    let output = capture_keyword("blanket");
    insta::assert_snapshot!(output);
}

#[test]
fn render_keyword_check() {
    let output = capture_keyword("check");
    insta::assert_snapshot!(output);
}

#[test]
fn render_keyword_impl() {
    let output = capture_keyword("impl");
    insta::assert_snapshot!(output);
}

#[test]
fn render_keyword_requires() {
    let output = capture_keyword("requires");
    insta::assert_snapshot!(output);
}

#[test]
fn render_keyword_associated() {
    let output = capture_keyword("associated");
    insta::assert_snapshot!(output);
}

#[test]
fn render_keyword_type() {
    let output = capture_keyword("type");
    insta::assert_snapshot!(output);
}

#[test]
fn render_keyword_types() {
    let output = capture_keyword("types");
    insta::assert_snapshot!(output);
}

#[test]
fn render_keyword_generic() {
    let output = capture_keyword("generic");
    insta::assert_snapshot!(output);
}

#[test]
fn render_keyword_generics() {
    let output = capture_keyword("generics");
    insta::assert_snapshot!(output);
}

#[test]
fn render_keyword_bounds() {
    let output = capture_keyword("bounds");
    insta::assert_snapshot!(output);
}

#[test]
fn render_keyword_extends() {
    let output = capture_keyword("extends");
    insta::assert_snapshot!(output);
}

#[test]
fn render_keyword_as() {
    let output = capture_keyword("as");
    insta::assert_snapshot!(output);
}

#[test]
fn render_keyword_upcast() {
    let output = capture_keyword("upcast");
    insta::assert_snapshot!(output);
}

#[test]
fn render_keyword_projection() {
    let output = capture_keyword("projection");
    insta::assert_snapshot!(output);
}

#[test]
fn render_keyword_self() {
    let output = capture_keyword("self");
    insta::assert_snapshot!(output);
}

#[test]
fn render_keyword_ts_instanceof() {
    let output = capture_keyword("instanceof");
    insta::assert_snapshot!(output);
}

#[test]
fn render_keyword_ts_new() {
    let output = capture_keyword("new");
    insta::assert_snapshot!(output);
}

#[test]
fn dispatch_keyword_class() {
    let db = simple_project();
    let output = describe_via_dispatch(&db, "class");
    insta::assert_snapshot!(output);
}

#[test]
fn dispatch_keyword_method_prefers_topic_over_builtin_member() {
    let db = simple_project();
    let output = describe_via_dispatch(&db, "method");
    assert!(
        output.contains("Declares a function member"),
        "`method` should resolve to the keyword topic, got:\n{output}"
    );
}

#[test]
fn dispatch_keyword_interfaces() {
    let db = simple_project();
    let output = describe_via_dispatch(&db, "interfaces");
    insta::assert_snapshot!(output);
}

#[test]
fn dispatch_keyword_google_ai_documents_gemini_client() {
    let db = simple_project();
    let output = describe_via_dispatch(&db, "google-ai");
    assert!(
        output.contains("Google AI Studio API")
            && output.contains("gemini-3.5-flash")
            && output.contains("GOOGLE_API_KEY")
            && output.contains("google.GeminiClient.new"),
        "google-ai documentation must explain the Gemini Developer API client:\n{output}"
    );
}

#[test]
fn dispatch_keyword_vertex_ai_documents_google_cloud_setup() {
    let db = simple_project();
    let output = describe_via_dispatch(&db, "vertex-ai");
    assert!(
        output.contains("Google Cloud Vertex AI")
            && output.contains("gemini-3.1-pro-preview")
            && output.contains("location = \"global\"")
            && output.contains("GOOGLE_CLOUD_PROJECT")
            && output.contains("Application Default Credentials"),
        "vertex-ai documentation must explain Google Cloud setup:\n{output}"
    );
}

#[test]
fn dispatch_nonexistent_keyword() {
    let db = simple_project();
    let output = describe_via_dispatch(&db, "nonexistent_keyword");
    assert!(
        output.starts_with("NOT FOUND:"),
        "expected NOT FOUND for non-keyword, got: {output}"
    );
}

#[test]
fn dispatch_root_prefix_resolves_user_item() {
    let db = simple_project();
    let output = describe_via_dispatch(&db, "root.Point");
    assert!(
        output.contains("class Point"),
        "expected user Point class, got: {output}"
    );
    insta::assert_snapshot!(output);
}

#[test]
fn dispatch_root_prefix_nonexistent() {
    let db = simple_project();
    let output = describe_via_dispatch(&db, "root.Nonexistent");
    assert!(
        output.starts_with("NOT FOUND:"),
        "expected NOT FOUND, got: {output}"
    );
}

#[test]
fn no_refs_omits_references_section_and_preserves_methods() {
    let db = make_db(&[(
        "lib.baml",
        r#"
class Counter {
    n: int
    function inc(self) -> int { self.n + 1 }
    function zero() -> Counter { Counter { n: 0 } }
}

function use_counter() -> int {
    let c = Counter.zero();
    c.inc()
}
"#,
    )]);
    let files = baml_compiler2_hir::compiler2_all_files(&db);
    let descs = baml_ide::describe::describe(&db, package(&db), &files, "Counter");
    assert_eq!(descs.len(), 1);
    let desc = &descs[0];
    assert!(
        !desc.references.is_empty(),
        "fixture should have at least one reference"
    );

    let with_refs = capture_description(&db, desc, 60);
    assert!(with_refs.contains("references ("), "{with_refs}");

    let options = DescribeOptions {
        include_refs: false,
        full_body: false,
    };
    let without_refs = capture_with(&plain(), &db, desc, 60, options);
    assert!(
        !without_refs.contains("references ("),
        "expected --no-refs to omit references section:\n{without_refs}"
    );
    assert!(without_refs.contains("methods:"), "{without_refs}");
    assert!(without_refs.contains("static_methods:"), "{without_refs}");
}

#[test]
fn full_body_flag_shows_entire_body_without_truncation() {
    let mut lines = String::from("function long_fn(x: int) -> int {\n    let acc = x;\n");
    for i in 0..45 {
        lines.push_str(&format!("    acc = acc + {i};\n"));
    }
    lines.push_str("    acc\n}\n");
    let db = make_db(&[("long.baml", &lines)]);
    let files = baml_compiler2_hir::compiler2_all_files(&db);
    let descs = baml_ide::describe::describe(&db, package(&db), &files, "long_fn");
    assert_eq!(descs.len(), 1);
    let desc = &descs[0];

    let default_out = capture_description(&db, desc, 20);
    assert!(
        default_out.contains("skipped") || default_out.contains("[INFO] showing"),
        "expected default tight budget to truncate long function:\n{default_out}"
    );

    let options = DescribeOptions {
        include_refs: false,
        full_body: true,
    };
    let full_out = capture_with(&plain(), &db, desc, 20, options);
    assert!(
        !full_out.contains("skipped") && !full_out.contains("[INFO] showing"),
        "expected --body to render full function without truncation:\n{full_out}"
    );
    assert!(full_out.contains("acc = acc + 44;"), "{full_out}");
    assert!(!full_out.contains("references ("), "{full_out}");
}
