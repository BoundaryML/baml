use baml_db::{SourceFile, baml_compiler2_hir};
use salsa::Setter;

use super::IncrementalTestDb;
use crate::engine::TestDbExt;

fn query_semantic_index(db: &baml_db::ProjectDatabase, file: SourceFile) {
    baml_compiler2_hir::prime_file_semantic_index(db, file);
}

#[test]
fn empty_package_check_avoids_dependency_interfaces_and_tracks_new_impls() {
    let mut test_db = IncrementalTestDb::new();
    let file = test_db
        .db_mut()
        .file("test.baml", "// No declarations yet.\n");

    let diagnostics = test_db.assert_not_executed(
        |db| db.check_file(file),
        &["package_interface", "normalized_alias_map"],
    );
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");

    file.set_text(test_db.db_mut()).to(r#"
interface Marker {}
class Subject {}
implement Marker for Subject {}
implement Marker for Subject {}
"#
    .to_string());
    let diagnostics = test_db.assert_not_executed(|db| db.check_file(file), &["package_interface"]);
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic.id == baml_compiler_diagnostics::DiagnosticId::OverlappingImplements
        }),
        "adding local implementations must invalidate the empty coherence result: {diagnostics:#?}",
    );
}

#[test]
fn editing_function_body_preserves_item_tree() {
    let mut test_db = IncrementalTestDb::new();

    let file = test_db.db_mut().file(
        "test.baml",
        r##"
function Greet(name: string) -> string {
    `Hello ${name}`
}
"##,
    );

    test_db.assert_executed(
        |db| {
            query_semantic_index(db, file);
        },
        &[("parse_typed", 1)],
    );

    file.set_text(test_db.db_mut()).to(r##"
function Greet(name: string) -> string {
    `Hi there ${name}!`
}
"##
    .to_string());

    test_db.assert_executed(
        |db| {
            query_semantic_index(db, file);
        },
        &[("parse_typed", 1)],
    );
}

#[test]
fn renaming_function_invalidates_item_tree() {
    let mut test_db = IncrementalTestDb::new();

    let file = test_db.db_mut().file(
        "test.baml",
        r##"
function OldName(x: string) -> string {
    `test`
}
"##,
    );

    test_db.assert_executed(
        |db| {
            query_semantic_index(db, file);
        },
        &[("parse_typed", 1)],
    );

    file.set_text(test_db.db_mut()).to(r##"
function NewName(x: string) -> string {
    `test`
}
"##
    .to_string());

    test_db.assert_executed(
        |db| {
            query_semantic_index(db, file);
        },
        &[("parse_typed", 1)],
    );
}

#[test]
fn adding_class_invalidates_item_tree() {
    let mut test_db = IncrementalTestDb::new();

    let file = test_db.db_mut().file(
        "test.baml",
        r#"
class Person {
    name: string
    age: int
}

class Address {
    street: string
    city: string
}
"#,
    );

    test_db.assert_executed(
        |db| {
            query_semantic_index(db, file);
        },
        &[("parse_typed", 1)],
    );

    file.set_text(test_db.db_mut()).to(r#"
class Person {
    name: string
    age: int
}

class Address {
    street: string
    city: string
}

class NewClass {
    value: string
}
"#
    .to_string());

    test_db.assert_executed(
        |db| {
            query_semantic_index(db, file);
        },
        &[("parse_typed", 1)],
    );
}

#[test]
fn comment_changes_recompute_item_tree() {
    let mut test_db = IncrementalTestDb::new();

    let file = test_db.db_mut().file(
        "test.baml",
        r#"
class MyClass {
    field: string
}
"#,
    );

    test_db.assert_executed(
        |db| {
            query_semantic_index(db, file);
        },
        &[("parse_typed", 1)],
    );

    file.set_text(test_db.db_mut()).to(r#"
// This is a comment
class MyClass {
    field: string
}
"#
    .to_string());

    test_db.assert_executed(
        |db| {
            query_semantic_index(db, file);
        },
        &[("parse_typed", 1)],
    );
}

#[test]
fn editing_one_file_doesnt_affect_other() {
    let mut test_db = IncrementalTestDb::new();

    let file_a = test_db.db_mut().file(
        "file_a.baml",
        r#"
class ClassA {
    field: string
}
"#,
    );

    let file_b = test_db.db_mut().file(
        "file_b.baml",
        r#"
class ClassB {
    value: int
}
"#,
    );

    query_semantic_index(test_db.db(), file_a);
    query_semantic_index(test_db.db(), file_b);

    file_a.set_text(test_db.db_mut()).to(r#"
class ClassA {
    field: string
    newField: int
}
"#
    .to_string());

    test_db.assert_executed(
        |db| {
            query_semantic_index(db, file_b);
        },
        &[("parse_typed", 0)],
    );

    test_db.assert_executed(
        |db| {
            query_semantic_index(db, file_a);
        },
        &[("parse_typed", 1)],
    );
}

#[test]
fn type_inference_cached_on_no_change() {
    let mut test_db = IncrementalTestDb::new();

    let file = test_db.db_mut().file(
        "test.baml",
        r##"
function Greet(name: string) -> string {
    `Hello ${name}`
}
"##,
    );

    test_db.assert_executed(|db| query_semantic_index(db, file), &[("parse_typed", 1)]);

    test_db.assert_executed(|db| query_semantic_index(db, file), &[("parse_typed", 0)]);
}

#[test]
fn type_inference_cached_on_whitespace_change() {
    let mut test_db = IncrementalTestDb::new();

    let file = test_db.db_mut().file(
        "test.baml",
        r##"function Greet(name: string) -> string {
    `Hello ${name}`
}"##,
    );

    test_db.assert_executed(|db| query_semantic_index(db, file), &[("parse_typed", 1)]);

    file.set_text(test_db.db_mut())
        .to(r##"function Greet(name: string) -> string {
    `Hello ${name}`
}


"##
        .to_string());

    test_db.assert_executed(|db| query_semantic_index(db, file), &[("parse_typed", 1)]);
}

#[test]
fn type_inference_invalidated_on_signature_change() {
    let mut test_db = IncrementalTestDb::new();

    let file = test_db.db_mut().file(
        "test.baml",
        r##"
function Greet(name: string) -> string {
    `Hello ${name}`
}
"##,
    );

    test_db.assert_executed(|db| query_semantic_index(db, file), &[("parse_typed", 1)]);

    file.set_text(test_db.db_mut()).to(r##"
function Greet(name: string) -> int {
    `Hello ${name}`
}
"##
    .to_string());

    test_db.assert_executed(|db| query_semantic_index(db, file), &[("parse_typed", 1)]);
}

// ── Firewall queries ─────────────────────────────────────────────────────────
//
// `file_semantic_index` is `no_eq`, so it always reports "changed" and anything
// reading the `ItemTree` through it re-runs on every keystroke. The per-item
// firewall queries are what stop that from propagating: they re-run, but their
// results only *compare* unequal when the item genuinely changed, so Salsa cuts
// off there.
//
// That only holds because the semantic half is span-free. Salsa keeps the old
// memoized value whenever the new one compares equal, so if `*_data` carried
// spans it would either lose cutoff (spans in `PartialEq`) or hand out stale
// ones (spans ignored by `PartialEq`). These tests pin both halves of that.

fn type_alias_loc<'db>(
    db: &'db baml_db::ProjectDatabase,
    file: SourceFile,
    name: &str,
) -> baml_compiler2_hir::loc::TypeAliasLoc<'db> {
    *baml_compiler2_hir::item_data::file_type_aliases(db, file)
        .iter()
        .find(|&&loc| {
            baml_compiler2_hir::item_data::type_alias_data(db, loc)
                .name
                .as_str()
                == name
        })
        .unwrap_or_else(|| unreachable!("type alias `{name}` should exist"))
}

#[test]
fn whitespace_edit_preserves_item_data_but_moves_spans() {
    let mut test_db = IncrementalTestDb::new();

    let file = test_db.db_mut().file("test.baml", "type Ids = int[]\n");

    let (data_before, span_before) = {
        let db = test_db.db();
        let loc = type_alias_loc(db, file, "Ids");
        (
            baml_compiler2_hir::item_data::type_alias_data(db, loc).clone(),
            baml_compiler2_hir::item_data::type_alias_source_map(db, loc).clone(),
        )
    };

    file.set_text(test_db.db_mut())
        .to("// a comment\ntype Ids = int[]\n".to_string());

    let (data_after, span_after) = {
        let db = test_db.db();
        let loc = type_alias_loc(db, file, "Ids");
        (
            baml_compiler2_hir::item_data::type_alias_data(db, loc).clone(),
            baml_compiler2_hir::item_data::type_alias_source_map(db, loc).clone(),
        )
    };

    assert_eq!(
        data_before, data_after,
        "a whitespace-only edit must not change the semantic data, or nothing downstream can cut off"
    );
    assert_ne!(
        span_before, span_after,
        "the source map must track the new positions — otherwise spans would go stale"
    );
}

#[test]
fn semantic_edit_changes_item_data() {
    let mut test_db = IncrementalTestDb::new();

    let file = test_db.db_mut().file("test.baml", "type Ids = int[]\n");

    let data_before = {
        let db = test_db.db();
        let loc = type_alias_loc(db, file, "Ids");
        baml_compiler2_hir::item_data::type_alias_data(db, loc).clone()
    };

    file.set_text(test_db.db_mut())
        .to("type Ids = string[]\n".to_string());

    let data_after = {
        let db = test_db.db();
        let loc = type_alias_loc(db, file, "Ids");
        baml_compiler2_hir::item_data::type_alias_data(db, loc).clone()
    };

    assert_ne!(data_before, data_after);
}

fn class_loc<'db>(
    db: &'db baml_db::ProjectDatabase,
    file: SourceFile,
    name: &str,
) -> baml_compiler2_hir::loc::ClassLoc<'db> {
    *baml_compiler2_hir::item_data::file_classes(db, file)
        .iter()
        .find(|&&loc| {
            baml_compiler2_hir::item_data::class_data(db, loc)
                .name
                .as_str()
                == name
        })
        .unwrap_or_else(|| unreachable!("class `{name}` should exist"))
}

fn function_loc<'db>(
    db: &'db baml_db::ProjectDatabase,
    file: SourceFile,
    name: &str,
) -> baml_compiler2_hir::loc::FunctionLoc<'db> {
    *baml_compiler2_hir::item_data::file_functions(db, file)
        .iter()
        .find(|&&loc| {
            baml_compiler2_hir::item_data::function_data(db, loc)
                .name
                .as_str()
                == name
        })
        .unwrap_or_else(|| unreachable!("function `{name}` should exist"))
}

/// Everything span-bearing in a `ClassData`, as an owned value.
///
/// `ClassData<'db>` holds `FunctionLoc<'db>`s, so even a clone keeps the `db`
/// borrow alive and cannot be held across an edit. `methods` is pure identity
/// and carries no spans, so projecting it away loses nothing these tests check.
type ClassFingerprint = (
    baml_base::Name,
    Vec<baml_compiler2_hir::item_data::GenericParamData>,
    baml_compiler2_hir::type_ref::TypeRefStore,
    Vec<baml_compiler2_hir::item_data::FieldData>,
);

fn class_fingerprint(
    db: &baml_db::ProjectDatabase,
    file: SourceFile,
    name: &str,
) -> ClassFingerprint {
    let data = baml_compiler2_hir::item_data::class_data(db, class_loc(db, file, name));
    (
        data.name.clone(),
        data.generic_params.clone(),
        data.type_refs.clone(),
        data.fields.clone(),
    )
}

#[test]
fn editing_one_class_preserves_the_others_data() {
    let mut test_db = IncrementalTestDb::new();

    let file = test_db.db_mut().file(
        "test.baml",
        "class Person {\n  name: string\n}\n\nclass Address {\n  city: string\n}\n",
    );

    let untouched_before = class_fingerprint(test_db.db(), file, "Address");

    file.set_text(test_db.db_mut()).to(
        "class Person {\n  name: string\n  age: int\n}\n\nclass Address {\n  city: string\n}\n"
            .to_string(),
    );

    let untouched_after = class_fingerprint(test_db.db(), file, "Address");
    let touched = class_fingerprint(test_db.db(), file, "Person");

    assert_eq!(
        untouched_before, untouched_after,
        "editing `Person` must not invalidate `Address` — that is the firewall"
    );
    assert_eq!(touched.3.len(), 2, "`Person` really did change");
}

/// `ast::RawAttribute` puts its span in its own `PartialEq`, and every
/// `TypeExprKind` variant holds `attrs`, so today a whitespace edit near any
/// `@description` makes the type compare unequal and silently destroys cutoff.
/// `ClassData` carries the span-free `Attribute` instead.
#[test]
fn moving_an_attribute_preserves_class_data() {
    let mut test_db = IncrementalTestDb::new();

    let file = test_db.db_mut().file(
        "test.baml",
        "class Person {\n  @sap.Description(text = \"who\")\n  name: string\n}\n",
    );

    let before = class_fingerprint(test_db.db(), file, "Person");

    file.set_text(test_db.db_mut()).to(
        "// a comment\nclass Person {\n  @sap.Description(text = \"who\")\n  name: string\n}\n"
            .to_string(),
    );

    let after = class_fingerprint(test_db.db(), file, "Person");

    assert_eq!(
        before, after,
        "moving an attribute must not change the semantic data"
    );
}

#[test]
fn editing_a_function_body_preserves_its_signature_data() {
    let mut test_db = IncrementalTestDb::new();

    let file = test_db.db_mut().file(
        "test.baml",
        "function Add(x: int, y: int) -> int {\n  x + y\n}\n",
    );

    let before = {
        let db = test_db.db();
        baml_compiler2_hir::item_data::function_data(db, function_loc(db, file, "Add")).clone()
    };

    file.set_text(test_db.db_mut())
        .to("function Add(x: int, y: int) -> int {\n  y + x + 0\n}\n".to_string());

    let after = {
        let db = test_db.db();
        baml_compiler2_hir::item_data::function_data(db, function_loc(db, file, "Add")).clone()
    };

    assert_eq!(
        before, after,
        "a body edit must not invalidate the signature"
    );
    assert_eq!(before.params.len(), 2);
}

/// A downstream consumer that reads spans out of the memoized source map, the
/// way a signature-lowering pass anchors its diagnostics.
#[salsa::tracked(returns(clone))]
fn signature_param_type_spans<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: baml_compiler2_hir::loc::FunctionLoc<'db>,
) -> Vec<text_size::TextRange> {
    use baml_compiler2_hir::{
        item_data::{function_data, function_source_map},
        type_ref::TypeRefKind,
    };

    let data = function_data(db, function);
    let source_map = function_source_map(db, function);
    let mut spans = Vec::new();
    let mut pending = vec![data.params[0].type_ref.expect("written type")];
    while let Some(id) = pending.pop() {
        spans.push(source_map.type_refs.span(id));
        if let TypeRefKind::Map { key, value } = &data.type_refs[id].kind {
            pending.extend([*value, *key]);
        }
    }
    spans
}

/// A signature's source map carries the nested spans that diagnostics anchor
/// on. An edit that only moves them must not let the source map cut off, or a
/// consumer reading those spans is never re-run and keeps the old positions.
#[test]
fn moving_a_function_refreshes_its_signature_type_spans() {
    fn param_type_texts(
        db: &baml_db::ProjectDatabase,
        file: SourceFile,
        text: &str,
    ) -> Vec<String> {
        signature_param_type_spans(db, function_loc(db, file, "lookup"))
            .iter()
            .map(|span| text[usize::from(span.start())..usize::from(span.end())].to_string())
            .collect()
    }
    let expected = [
        "map<string, map<string, int>>",
        "string",
        "map<string, int>",
        "string",
        "int",
    ];

    let mut test_db = IncrementalTestDb::new();
    let before_text = "function lookup(table: map<string, map<string, int>>) -> int {\n  1\n}\n";
    let file = test_db.db_mut().file("test.baml", before_text);
    assert_eq!(param_type_texts(test_db.db(), file, before_text), expected);

    let after_text =
        "// a comment\nfunction lookup(table: map<string, map<string, int>>) -> int {\n  1\n}\n";
    file.set_text(test_db.db_mut()).to(after_text.to_string());
    assert_eq!(
        param_type_texts(test_db.db(), file, after_text),
        expected,
        "a span-reading consumer must re-run when the signature's types move"
    );
}

#[test]
fn function_scope_index_agrees_with_the_span_join_it_replaces() {
    let mut test_db = IncrementalTestDb::new();

    let file = test_db.db_mut().file(
        "test.baml",
        "function Add(x: int, y: int) -> int {\n  x + y\n}\n\n\
         function Sub(x: int, y: int) -> int {\n  x - y\n}\n\n\
         class Holder {\n  n: int\n\n  function get(self) -> int {\n    self.n\n  }\n}\n",
    );

    let db = test_db.db();
    let index = baml_compiler2_hir::ide::file_scope_map(db, file);
    let functions = baml_compiler2_hir::item_data::file_functions(db, file);

    for &loc in functions {
        let func = baml_compiler2_hir::item_data::function_data(db, loc);
        let func_span = baml_compiler2_hir::item_data::function_source_map(db, loc).span;

        let legacy = index
            .scope_ids()
            .iter()
            .copied()
            .find(|scope_id| {
                let scope = index.scope(scope_id.file_scope_id(db));
                matches!(scope.kind, baml_compiler2_hir::scope::ScopeKind::Function)
                    && scope.range == func_span
                    && scope.name.as_ref() == Some(&func.name)
            })
            .map(|scope| scope.file_scope_id(db));

        let indexed = baml_compiler2_hir::item_data::function_scope(db, loc)
            .map(|scope| scope.file_scope_id(db));

        assert_eq!(
            legacy, indexed,
            "index and span-join disagree for function `{}`",
            func.name
        );
        assert!(indexed.is_some(), "`{}` should have a scope", func.name);
    }
}

#[test]
fn function_scope_survives_a_whitespace_edit() {
    let mut test_db = IncrementalTestDb::new();

    let file = test_db.db_mut().file(
        "test.baml",
        "function Add(x: int, y: int) -> int {\n  x + y\n}\n",
    );

    let before = {
        let db = test_db.db();
        let loc = function_loc(db, file, "Add");
        baml_compiler2_hir::item_data::function_scope(db, loc).map(|scope| scope.file_scope_id(db))
    };

    file.set_text(test_db.db_mut())
        .to("// pushed down\nfunction Add(x: int, y: int) -> int {\n  x + y\n}\n".to_string());

    let after = {
        let db = test_db.db();
        let loc = function_loc(db, file, "Add");
        baml_compiler2_hir::item_data::function_scope(db, loc).map(|scope| scope.file_scope_id(db))
    };

    assert!(before.is_some());
    assert_eq!(
        before, after,
        "the item↔scope link must not depend on where the item sits in the file"
    );
}

/// `Scope::owner` is the inverse and must round-trip.
#[test]
fn scope_owner_round_trips() {
    let mut test_db = IncrementalTestDb::new();

    let file = test_db
        .db_mut()
        .file("test.baml", "function Add(x: int) -> int {\n  x\n}\n");

    let db = test_db.db();
    let loc = function_loc(db, file, "Add");
    let scope = baml_compiler2_hir::item_data::function_scope(db, loc).expect("scope");

    assert_eq!(
        baml_compiler2_hir::ide::file_scope_map(db, file)
            .scope(scope.file_scope_id(db))
            .owner,
        Some(baml_compiler2_hir::item_data::ScopeOwner::Function(loc)),
    );
}

#[test]
fn method_owner_index_agrees_with_the_scans_it_replaces() {
    let mut test_db = IncrementalTestDb::new();

    let file = test_db.db_mut().file(
        "test.baml",
        r#"
interface Greeter {
    function greet(self) -> string
    function shout(self) -> string throws never {
        "HI"
    }
}

class Person {
    name: string

    function rename(self, name: string) -> string throws never {
        name
    }

    implements Greeter {
        function greet(self) -> string throws never {
            self.name
        }
    }
}

class Robot {
    id: string
}

// A simple `implements I for C` is merged onto the class during AST lowering
// as an in-class block; its methods stay Impl-owned either way (the block
// spelling is syntax, not ownership).
implements Greeter for Robot {
    function greet(self) -> string throws never {
        self.id
    }
}

interface Valued<T> {
    function get(self) -> T
}

class Box<T> {
    value: T
}

implements<T> Valued<T> for Box<T> {
    function get(self) -> T throws never {
        self.value
    }
}

function free_standing(x: int) -> int throws never {
    x
}
"#,
    );

    let db = test_db.db();
    assert!(!baml_compiler2_hir::item_data::file_functions(db, file).is_empty());

    let mut cases = (0usize, 0usize, 0usize, 0usize);
    for &loc in baml_compiler2_hir::item_data::file_functions(db, file) {
        let func_name = baml_compiler2_hir::item_data::function_data(db, loc)
            .name
            .clone();

        let by_class = baml_compiler2_hir::item_data::file_classes(db, file)
            .iter()
            .copied()
            .find(|&class_loc| {
                baml_compiler2_hir::item_data::class_data(db, class_loc)
                    .methods
                    .contains(&loc)
            });
        let by_interface = baml_compiler2_hir::item_data::file_interfaces(db, file)
            .iter()
            .copied()
            .find(|&iface_loc| {
                baml_compiler2_hir::item_data::interface_data(db, iface_loc)
                    .methods
                    .contains(&loc)
            });
        let by_impl = baml_compiler2_hir::item_data::file_impls(db, file)
            .iter()
            .copied()
            .find(|&impl_loc| {
                baml_compiler2_hir::item_data::impl_block_data(db, impl_loc)
                    .methods
                    .contains(&loc)
            });

        let indexed = baml_compiler2_hir::item_data::method_owner(db, loc);

        use baml_compiler2_hir::item_data::MethodOwner;
        match (by_class, by_interface, by_impl) {
            (Some(class_loc), None, None) => {
                cases.0 += 1;
                assert!(
                    matches!(indexed, Some(MethodOwner::Class(c)) if c == class_loc),
                    "class scan and index disagree for {func_name:?}"
                );
            }
            (None, Some(iface_loc), None) => {
                cases.1 += 1;
                assert!(
                    matches!(indexed, Some(MethodOwner::Interface(i)) if i == iface_loc),
                    "interface scan and index disagree for {func_name:?}"
                );
            }
            (None, None, Some(impl_loc)) => {
                cases.2 += 1;
                assert!(
                    matches!(indexed, Some(MethodOwner::Impl(b)) if b == impl_loc),
                    "impl scan and index disagree for {func_name:?}"
                );
            }
            (None, None, None) => {
                cases.3 += 1;
                assert_eq!(
                    indexed, None,
                    "top-level function {func_name:?} should have no owner"
                );
            }
            other => unreachable!(
                "a method can only have one owner; scans returned {other:?} for {func_name:?}"
            ),
        }
    }

    assert!(cases.0 >= 1, "expected a plain class method");
    assert!(cases.1 >= 1, "expected an interface default method");
    assert!(
        cases.2 >= 2,
        "expected impl methods (in-body + out-of-body)"
    );
    assert!(cases.3 >= 1, "expected a top-level function");
}

/// A signature's tracked, span-free form must survive whitespace *and* body
/// edits untouched, the synthetic effect parameters of callback params with
/// omitted throws included.
#[test]
fn function_data_cuts_off_and_opens_callbacks() {
    let mut test_db = IncrementalTestDb::new();

    let file = test_db.db_mut().file(
        "test.baml",
        "function Apply(x: int, f: (int) -> int) -> int throws never {\n  f(x)\n}\n",
    );

    let before = {
        let db = test_db.db();
        let loc = function_loc(db, file, "Apply");
        baml_compiler2_hir::item_data::function_data(db, loc).clone()
    };

    // The callback param `f` omits its throws: it opens to a synthetic effect
    // parameter.
    assert_eq!(
        before.synthetic_effect_params.len(),
        1,
        "callback with omitted throws should mint one effect param"
    );
    assert_eq!(before.params.len(), 2);

    file.set_text(test_db.db_mut()).to(
        "// moved\nfunction Apply(x: int, f: (int) -> int) -> int throws never {\n  f(x) + 0\n}\n"
            .to_string(),
    );

    let after = {
        let db = test_db.db();
        let loc = function_loc(db, file, "Apply");
        baml_compiler2_hir::item_data::function_data(db, loc).clone()
    };

    assert_eq!(
        before, after,
        "whitespace/body edits must not change the signature"
    );
}

fn query_hir_ty_inference(db: &baml_db::ProjectDatabase, file: SourceFile) {
    for owner in baml_compiler2_hir::body::file_body_owners(db, file) {
        let _ = baml_compiler2_hir_ty::infer::infer_body(db, owner);
    }
}

#[test]
fn hir_ty_inference_cached_on_repeat() {
    let mut test_db = IncrementalTestDb::new();
    let file = test_db.db_mut().file(
        "test.baml",
        "function f(x: int) -> int throws never {\n    x + 1\n}\n",
    );

    test_db.assert_executed(
        |db| query_hir_ty_inference(db, file),
        &[("infer_function_body", 1)],
    );
    test_db.assert_not_executed(
        |db| query_hir_ty_inference(db, file),
        &[
            "infer_function_body",
            "function_signature",
            "callable_throws",
        ],
    );
}

#[test]
fn hir_ty_editing_one_file_preserves_other_files_inference() {
    let mut test_db = IncrementalTestDb::new();
    let file_a = test_db.db_mut().file(
        "a.baml",
        "function alpha() -> int throws never {\n    1\n}\n",
    );
    let file_b = test_db.db_mut().file(
        "b.baml",
        "function beta() -> int throws never {\n    2\n}\n",
    );

    test_db.assert_executed(
        |db| {
            query_hir_ty_inference(db, file_a);
            query_hir_ty_inference(db, file_b);
        },
        &[("infer_function_body", 2)],
    );

    file_b
        .set_text(test_db.db_mut())
        .to("function beta() -> int throws never {\n    3\n}\n".to_string());

    test_db.assert_not_executed(
        |db| query_hir_ty_inference(db, file_a),
        &["infer_function_body"],
    );
}

#[test]
fn hir_ty_body_edit_with_stable_signature_does_not_reinfer_callers() {
    let mut test_db = IncrementalTestDb::new();
    let file_a = test_db.db_mut().file(
        "a.baml",
        "function callee() -> int throws never {\n    1\n}\n",
    );
    let file_b = test_db.db_mut().file(
        "b.baml",
        "function caller() -> int throws never {\n    callee()\n}\n",
    );

    test_db.assert_executed(
        |db| {
            query_hir_ty_inference(db, file_a);
            query_hir_ty_inference(db, file_b);
        },
        &[("infer_function_body", 2)],
    );

    file_a
        .set_text(test_db.db_mut())
        .to("function callee() -> int throws never {\n    2\n}\n".to_string());

    test_db.assert_executed(
        |db| {
            query_hir_ty_inference(db, file_a);
            query_hir_ty_inference(db, file_b);
        },
        &[("infer_function_body", 1)],
    );
}

#[test]
fn hir_ty_same_file_comment_edit_skips_inference() {
    let mut test_db = IncrementalTestDb::new();
    let file = test_db.db_mut().file(
        "test.baml",
        "function alpha(x: int) -> int throws never {\n    let y = x + 1;\n    y\n}\n\n\
         function beta(a: int) -> int throws never {\n    let b = a * 2;\n    b\n}\n",
    );

    test_db.assert_executed(
        |db| query_hir_ty_inference(db, file),
        &[("infer_function_body", 2)],
    );

    // Leading comment shifts every byte offset in the file.
    file.set_text(test_db.db_mut()).to(
        "// leading comment\nfunction alpha(x: int) -> int throws never {\n    let y = x + 1;\n    y\n}\n\n\
         function beta(a: int) -> int throws never {\n    let b = a * 2;\n    b\n}\n"
            .to_string(),
    );

    test_db.assert_executed(
        |db| query_hir_ty_inference(db, file),
        &[("infer_function_body", 0)],
    );
}

#[test]
fn hir_ty_same_file_sibling_edit_only_reinfers_edited_function() {
    let mut test_db = IncrementalTestDb::new();
    let file = test_db.db_mut().file(
        "test.baml",
        "function alpha(x: int) -> int throws never {\n    let y = x + 1;\n    y\n}\n\n\
         function beta(a: int) -> int throws never {\n    let b = a * 2;\n    b\n}\n",
    );

    test_db.assert_executed(
        |db| query_hir_ty_inference(db, file),
        &[("infer_function_body", 2)],
    );

    // Edit `alpha` AND introduce a nested block scope inside `alpha`, shifting
    // all subsequent `FileScopeId`s in the file while leaving `beta` untouched.
    file.set_text(test_db.db_mut()).to(
        "function alpha(x: int) -> int throws never {\n    {\n        let y = x + 2;\n        y\n    }\n}\n\n\
         function beta(a: int) -> int throws never {\n    let b = a * 2;\n    b\n}\n"
            .to_string(),
    );

    test_db.assert_executed(
        |db| query_hir_ty_inference(db, file),
        &[("infer_function_body", 1)],
    );
}

#[test]
fn mir_comment_edit_reuses_inference_and_interface_fragment() {
    let mut test_db = IncrementalTestDb::new();
    let file = test_db.db_mut().file(
        "test.baml",
        "function alpha(x: int) -> int throws never {\n    let y = x + 1;\n    y\n}\n",
    );
    let root = test_db.db().workspace_root().expect("workspace root");

    test_db.assert_executed(
        |db| {
            let _ =
                baml_compiler2_mir::bcu::lower_package(db, root, baml_compiler2_mir::OptLevel::One);
        },
        &[
            ("infer_function_body", 1),
            ("infer_parameter_defaults", 1),
            ("file_interface_fragment", 1),
        ],
    );

    file.set_text(test_db.db_mut()).to(
        "// leading comment\nfunction alpha(x: int) -> int throws never {\n    let y = x + 1;\n    y\n}\n"
            .to_string(),
    );

    test_db.assert_not_executed(
        |db| {
            let _ =
                baml_compiler2_mir::bcu::lower_package(db, root, baml_compiler2_mir::OptLevel::One);
        },
        &[
            "infer_function_body",
            "infer_parameter_defaults",
            "file_interface_fragment",
        ],
    );
}

#[test]
fn check_file_comment_and_sibling_edits_preserve_untouched_functions() {
    let mut test_db = IncrementalTestDb::new();
    let file = test_db.db_mut().file(
        "test.baml",
        "function alpha(x: int) -> int throws never {\n    let y = x + 1;\n    y\n}\n\n\
         function beta(a: int) -> int throws never {\n    let b = a * 2;\n    b\n}\n",
    );

    let diags = test_db.assert_executed(|db| db.check_file(file), &[("infer_function_body", 2)]);
    assert!(diags.is_empty(), "{diags:#?}");

    // 1. Leading comment shifts every byte offset in the file: zero bodies re-inferred.
    file.set_text(test_db.db_mut()).to(
        "// leading comment\nfunction alpha(x: int) -> int throws never {\n    let y = x + 1;\n    y\n}\n\n\
         function beta(a: int) -> int throws never {\n    let b = a * 2;\n    b\n}\n"
            .to_string(),
    );
    let diags = test_db.assert_not_executed(
        |db| db.check_file(file),
        &["infer_function_body", "infer_parameter_defaults"],
    );
    assert!(diags.is_empty(), "{diags:#?}");

    // 2. Editing `alpha` with a new nested block shifts `beta`'s `FileScopeId`,
    //    yet only `alpha` re-infers.
    file.set_text(test_db.db_mut()).to(
        "// leading comment\nfunction alpha(x: int) -> int throws never {\n    {\n        let y = x + 2;\n        y\n    }\n}\n\n\
         function beta(a: int) -> int throws never {\n    let b = a * 2;\n    b\n}\n"
            .to_string(),
    );
    let diags = test_db.assert_executed(|db| db.check_file(file), &[("infer_function_body", 1)]);
    assert!(diags.is_empty(), "{diags:#?}");
}

#[test]
fn duplicate_name_comment_edit_skips_package_items() {
    let mut test_db = IncrementalTestDb::new();
    let file = test_db
        .db_mut()
        .file("dup.baml", "class Dup {}\nclass Dup {}\n");
    let root = test_db.db().workspace_root().expect("workspace root");

    test_db.assert_executed(
        |db| {
            let items = baml_compiler2_hir::package::package_items(db, root);
            assert_eq!(items.conflicts().len(), 1);
        },
        &[("package_items", 1)],
    );

    file.set_text(test_db.db_mut())
        .to("// leading comment\nclass Dup {}\nclass Dup {}\n".to_string());

    test_db.assert_executed(
        |db| {
            let items = baml_compiler2_hir::package::package_items(db, root);
            assert_eq!(items.conflicts().len(), 1);
        },
        &[("package_items", 0)],
    );
}
