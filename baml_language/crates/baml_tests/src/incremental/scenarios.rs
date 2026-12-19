use baml_db::{SourceFile, baml_compiler2_hir};
use salsa::Setter;

use super::IncrementalTestDb;
use crate::engine::TestDbExt;

fn query_semantic_index(db: &baml_db::ProjectDatabase, file: SourceFile) {
    let _ = baml_compiler2_hir::file_semantic_index(db, file);
}

#[test]
fn empty_package_check_avoids_dependency_interfaces_and_tracks_new_impls() {
    let mut test_db = IncrementalTestDb::new();
    let file = test_db
        .db_mut()
        .file("test.baml", "// No declarations yet.\n");

    let diagnostics = test_db.assert_not_executed(
        |db| db.check_file(file),
        &[
            "package_resolution_context",
            "package_interface",
            "normalized_alias_map",
        ],
    );
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");

    file.set_text(test_db.db_mut()).to(r#"
interface Marker {}
class Subject {}
implement Marker for Subject {}
implement Marker for Subject {}
"#
    .to_string());
    let diagnostics =
        test_db.assert_not_executed(|db| db.check_file(file), &["package_resolution_context"]);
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
    client: GPT4
    prompt: `Hello ${name}`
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
    client: GPT4
    prompt: `Hi there ${name}!`
}
"##
    .to_string());

    test_db.assert_executed(
        |db| {
            query_semantic_index(db, file);
        },
        &[
            ("parse_typed", 1),
        ],
    );
}

#[test]
fn renaming_function_invalidates_item_tree() {
    let mut test_db = IncrementalTestDb::new();

    let file = test_db.db_mut().file(
        "test.baml",
        r##"
function OldName(x: string) -> string {
    client: GPT4
    prompt: `test`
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
    client: GPT4
    prompt: `test`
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
    name string
    age int
}

class Address {
    street string
    city string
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
    name string
    age int
}

class Address {
    street string
    city string
}

class NewClass {
    value string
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
    field string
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
    field string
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
    field string
}
"#,
    );

    let file_b = test_db.db_mut().file(
        "file_b.baml",
        r#"
class ClassB {
    value int
}
"#,
    );

    query_semantic_index(test_db.db(), file_a);
    query_semantic_index(test_db.db(), file_b);

    file_a.set_text(test_db.db_mut()).to(r#"
class ClassA {
    field string
    newField int
}
"#
    .to_string());

    test_db.assert_executed(
        |db| {
            query_semantic_index(db, file_b);
        },
        &[
            ("parse_typed", 0),
        ],
    );

    test_db.assert_executed(
        |db| {
            query_semantic_index(db, file_a);
        },
        &[
            ("parse_typed", 1),
        ],
    );
}

#[test]
fn type_inference_cached_on_no_change() {
    let mut test_db = IncrementalTestDb::new();

    let file = test_db.db_mut().file(
        "test.baml",
        r##"
function Greet(name: string) -> string {
    client: GPT4
    prompt: `Hello ${name}`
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
    client: GPT4
    prompt: `Hello ${name}`
}"##,
    );

    test_db.assert_executed(|db| query_semantic_index(db, file), &[("parse_typed", 1)]);

    file.set_text(test_db.db_mut())
        .to(r##"function Greet(name: string) -> string {
    client: GPT4
    prompt: `Hello ${name}`
}


"##
        .to_string());

    test_db.assert_executed(
        |db| query_semantic_index(db, file),
        &[
            ("parse_typed", 1),
        ],
    );
}

#[test]
fn type_inference_invalidated_on_signature_change() {
    let mut test_db = IncrementalTestDb::new();

    let file = test_db.db_mut().file(
        "test.baml",
        r##"
function Greet(name: string) -> string {
    client: GPT4
    prompt: `Hello ${name}`
}
"##,
    );

    test_db.assert_executed(|db| query_semantic_index(db, file), &[("parse_typed", 1)]);

    file.set_text(test_db.db_mut()).to(r##"
function Greet(name: string) -> int {
    client: GPT4
    prompt: `Hello ${name}`
}
"##
    .to_string());

    test_db.assert_executed(|db| query_semantic_index(db, file), &[("parse_typed", 1)]);
}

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

type ClassFingerprint = (
    baml_base::Name,
    Vec<baml_compiler2_hir::item_data::GenericParamData>,
    baml_compiler2_hir::type_ref::TypeRefStore,
    Vec<baml_compiler2_hir::item_data::FieldData>,
    baml_compiler2_hir::item_tree::ClassAttrs,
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
        data.attrs.clone(),
    )
}

#[test]
fn editing_one_class_preserves_the_others_data() {
    let mut test_db = IncrementalTestDb::new();

    let file = test_db.db_mut().file(
        "test.baml",
        "class Person {\n  name string\n}\n\nclass Address {\n  city string\n}\n",
    );

    let untouched_before = class_fingerprint(test_db.db(), file, "Address");

    file.set_text(test_db.db_mut()).to(
        "class Person {\n  name string\n  age int\n}\n\nclass Address {\n  city string\n}\n"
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

#[test]
fn moving_an_attribute_preserves_class_data() {
    let mut test_db = IncrementalTestDb::new();

    let file = test_db.db_mut().file(
        "test.baml",
        "class Person {\n  name string @description(\"who\")\n}\n",
    );

    let before = class_fingerprint(test_db.db(), file, "Person");

    file.set_text(test_db.db_mut())
        .to("// a comment\nclass Person {\n  name string @description(\"who\")\n}\n".to_string());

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

#[salsa::tracked(returns(clone))]
fn signature_param_type_spans<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: baml_compiler2_hir::loc::FunctionLoc<'db>,
) -> Vec<text_size::TextRange> {
    baml_compiler2_hir::signature::function_signature(db, function).params[0]
        .ty
        .spans()
}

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
         class Holder {\n  n int\n\n  function get(self) -> int {\n    self.n\n  }\n}\n\n\
         function Greet(name: string) -> string {\n  \
         client: \"openai/gpt-4o-mini\"\n  prompt: `Hello ${name}`\n}\n",
    );

    let db = test_db.db();
    let index = baml_compiler2_hir::file_semantic_index(db, file);
    let functions = baml_compiler2_hir::item_data::file_functions(db, file);
    let companions = functions
        .iter()
        .filter(|&&loc| {
            !matches!(
                baml_compiler2_hir::item_data::function_data(db, loc)
                    .metadata
                    .origin,
                baml_compiler2_ast::FunctionOrigin::UserDefined
            )
        })
        .count();
    assert!(
        companions > 0,
        "fixture should synthesize companions; got {} functions, none synthetic",
        functions.len()
    );

    for &loc in functions {
        let func = baml_compiler2_hir::item_data::function_data(db, loc);
        let func_span = baml_compiler2_hir::item_data::function_source_map(db, loc).span;

        let legacy = index
            .scope_ids
            .iter()
            .copied()
            .find(|scope_id| {
                let scope = &index.scopes[scope_id.file_scope_id(db).index() as usize];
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
        baml_compiler2_hir::item_data::scope_owner(db, scope),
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
    name string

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
    id string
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
    value T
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

#[test]
fn elaborated_function_data_cuts_off_and_still_elaborates() {
    let mut test_db = IncrementalTestDb::new();

    let file = test_db.db_mut().file(
        "test.baml",
        "function Apply(x: int, f: (int) -> int) -> int throws never {\n  f(x)\n}\n",
    );

    let before = {
        let db = test_db.db();
        let loc = function_loc(db, file, "Apply");
        baml_compiler2_hir::item_data::elaborated_function_data(db, loc).clone()
    };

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
        baml_compiler2_hir::item_data::elaborated_function_data(db, loc).clone()
    };

    assert_eq!(
        before, after,
        "whitespace/body edits must not change the elaborated signature"
    );
}

#[test]
fn editing_a_function_prompt_preserves_its_llm_meta() {
    let mut test_db = IncrementalTestDb::new();

    let file = test_db.db_mut().file(
        "test.baml",
        "function Greet(name: string) -> string {\n  client: GPT4\n  prompt: `Hi ${name}`\n}\n",
    );

    let before = {
        let db = test_db.db();
        baml_compiler2_hir::item_data::function_llm_meta(db, function_loc(db, file, "Greet"))
            .clone()
    };

    file.set_text(test_db.db_mut()).to(
        "function Greet(name: string) -> string {\n  client: GPT4\n  prompt: `Hello there ${name}!`\n}\n"
            .to_string(),
    );

    let after = {
        let db = test_db.db();
        baml_compiler2_hir::item_data::function_llm_meta(db, function_loc(db, file, "Greet"))
            .clone()
    };

    assert!(before.is_some(), "`Greet` is an LLM function");
    assert_eq!(
        before, after,
        "a prompt-only edit must not change is_llm/client — the projection exists to exclude the prompt"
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

fn query_effects(db: &baml_db::ProjectDatabase, files: &[SourceFile]) {
    for &file in files {
        for &function in baml_compiler2_hir::item_data::file_functions(db, file) {
            let _ = baml_compiler2_hir_ty::effects::function_effects(db, function);
        }
    }
}

#[test]
fn editing_a_function_outside_a_cycle_does_not_resolve_the_cycle() {
    let mut test_db = IncrementalTestDb::new();
    let cycle = test_db.db_mut().file(
        "cycle.baml",
        r#"
function a(n: int) -> int { if (n > 0) { b(n - 1) } else { 0 } }
function b(n: int) -> int { baml.io.println("b"); a(n) }
function top() -> int { a(1) + other() }
"#,
    );
    let leaf = test_db
        .db_mut()
        .file("leaf.baml", "function other() -> int { 2 }\n");
    let files = [cycle, leaf];

    test_db.assert_executed(|db| query_effects(db, &files), &[("cycle_analysis", 1)]);

    leaf.set_text(test_db.db_mut())
        .to("function other() -> int { 3 }\n".to_string());
    test_db.assert_executed(
        |db| query_effects(db, &files),
        &[("function_analysis", 1), ("cycle_analysis", 0)],
    );
}
