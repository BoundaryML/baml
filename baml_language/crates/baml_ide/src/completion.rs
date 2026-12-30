//! Completions: what can be written at the cursor.
//!
//! rust-analyzer's shape, in three parts that never trade jobs.
//!
//! **Analysis** (`context`) answers *what kind of position is this, and
//! what does the qualifier before it mean*. It classifies on a SPECULATIVE
//! parse — the file with a marker identifier spliced in at the cursor —
//! because a completion position is almost always a parse error in the real
//! text, and it resolves the dot before the cursor ONCE, into a
//! `context::DotTarget`, against the real file's recorded facts.
//!
//! **Providers** (`members`, `values`, `args`, `record`) answer
//! *what goes here*: one match arm per analysis, each enumerating from a
//! compiler enumeration and filtering to what a reader can write at the
//! position. No provider re-derives the position it was handed.
//!
//! **Presentation** (the [`completions`] accumulator and `render`) answers
//! *how an offer looks*: insert text, kind, and relevance are decided in the
//! accumulator, detail and documentation in the renderer — each rule stated
//! once, holding for every provider at once.

mod args;
mod completions;
mod context;
mod declarations;
mod item;
mod members;
mod record;
mod render;
mod types;
mod values;

use baml_base::SourceFile;
pub use item::{Completion, CompletionInsert, CompletionKind, CompletionRelevance};
use text_size::TextSize;

use self::{
    completions::Completions,
    context::{CompletionAnalysis, CompletionContext, PathKind},
};

/// Everything that can be written at `offset`, best first.
///
/// Regular function (not cached): the expensive parts (parsing, the semantic
/// index, inference, member enumeration) are Salsa-cached underneath, and the
/// speculative parse is one lex+parse of one file.
pub fn completions(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    offset: TextSize,
) -> Vec<Completion> {
    let Some(context) = CompletionContext::new(db, file, offset) else {
        return Vec::new();
    };
    // The fragment already typed. The accumulator reads it to decide whether
    // the reader is reaching for a package's internals on purpose.
    let typed = &file.text(db)[context.source_range];
    let mut out = Completions::new(db, file, context.source_range, typed);
    match &context.analysis {
        CompletionAnalysis::Path {
            kind,
            qualifier: Some(target),
        } => {
            members::complete(db, file, target, *kind, &mut out);
        }
        CompletionAnalysis::Path {
            kind: PathKind::Expr,
            qualifier: None,
        } => {
            values::complete(db, file, offset, &mut out);
        }
        CompletionAnalysis::Path {
            kind: PathKind::Type,
            qualifier: None,
        } => {
            types::complete(db, file, offset, &mut out);
        }
        CompletionAnalysis::CallArgument { call } => {
            // A slot takes a named argument OR an expression, so it offers
            // both; relevance is what puts the callee's own labels first.
            args::complete(call, &mut out);
            values::complete(db, file, offset, &mut out);
        }
        CompletionAnalysis::RecordField { literal } => {
            record::complete(db, literal, &mut out);
        }
        CompletionAnalysis::Item { container } => {
            declarations::complete_items(*container, &mut out);
        }
        CompletionAnalysis::Attribute { positions } => {
            declarations::complete_attributes(db, file, positions, &mut out);
        }
        CompletionAnalysis::Unsupported => {}
    }
    out.into_sorted()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::CursorTest;

    fn complete(test: &CursorTest) -> Vec<Completion> {
        completions(&test.db, test.cursor.file, test.cursor.offset)
    }

    fn labels(items: &[Completion]) -> Vec<&str> {
        items.iter().map(|item| item.label.as_str()).collect()
    }

    #[test]
    fn a_bare_dot_offers_the_receivers_members() {
        let test = CursorTest::new(
            r#"function f() -> int {
    let a = "hi";
    a.<[CURSOR]
    0
}
"#,
        );
        let items = complete(&test);
        let labels = labels(&items);
        for expected in ["length", "trim", "to_upper_case"] {
            assert!(
                labels.contains(&expected),
                "string receiver should offer `{expected}`, got {labels:?}"
            );
        }
    }

    #[test]
    fn a_partial_member_replaces_only_what_was_typed() {
        let test = CursorTest::new(
            r#"function f() -> int {
    let a = "hi";
    let b = a.le<[CURSOR];
    0
}
"#,
        );
        let items = complete(&test);
        let length = items
            .iter()
            .find(|item| item.label == "length")
            .expect("a partially typed member still completes from the receiver");
        let text = test.cursor.file.text(&test.db);
        assert_eq!(
            &text[length.source_range], "le",
            "an accepted item replaces the fragment already typed, nothing more"
        );
    }

    #[test]
    fn a_class_receiver_offers_its_fields_and_methods() {
        let test = CursorTest::new(
            r#"class Point {
    x: int
    y: int

    /// The origin distance, squared.
    function norm2(self) -> int throws never { self.x * self.x + self.y * self.y }
}

function f(p: Point) -> int {
    p.<[CURSOR]
    0
}
"#,
        );
        let items = complete(&test);
        let labels = labels(&items);
        assert!(labels.contains(&"x") && labels.contains(&"y"), "{labels:?}");

        let norm2 = items
            .iter()
            .find(|item| item.label == "norm2")
            .expect("the class method completes");
        assert_eq!(norm2.kind, CompletionKind::Method);
        assert_eq!(
            norm2.insert,
            CompletionInsert::Snippet("norm2($0)".to_string()),
            "a method inserts its call, with the cursor between the parentheses"
        );
        assert_eq!(
            norm2.documentation.as_deref(),
            Some("The origin distance, squared."),
            "the declaration's own docs travel with the item"
        );
        assert!(
            norm2
                .detail
                .as_deref()
                .is_some_and(|detail| detail.contains("norm2() -> int")),
            "detail is the signature hover renders, minus the receiver the \
             reader already wrote; got {:?}",
            norm2.detail
        );

        let x = items.iter().find(|item| item.label == "x").unwrap();
        assert_eq!(x.kind, CompletionKind::Field);
        assert_eq!(x.detail.as_deref(), Some("int"));
        assert_eq!(x.insert, CompletionInsert::Plain("x".to_string()));
    }

    #[test]
    fn a_bounded_type_variable_offers_the_members_its_bound_declares() {
        // The payoff of enumerating in the owner's param env: `T` has
        // members only because the function declared the bound.
        let test = CursorTest::new(
            r#"function biggest<T extends baml.ops.Compare>(a: T, b: T) -> T throws never {
    a.<[CURSOR]
    a
}
"#,
        );
        let labels = labels(&complete(&test))
            .into_iter()
            .map(str::to_string)
            .collect::<Vec<_>>();
        assert!(
            labels.iter().any(|label| label == "lt"),
            "a `Compare`-bounded receiver offers the interface's members, got {labels:?}"
        );
    }

    #[test]
    fn an_inherent_member_sorts_above_one_reached_through_an_interface() {
        let test = CursorTest::new(
            r#"class Tag {
    name: string

    function label(self) -> string throws never { self.name }
}

function f(t: Tag) -> int {
    t.<[CURSOR]
    0
}
"#,
        );
        let items = complete(&test);
        let own = items
            .iter()
            .position(|item| item.label == "label")
            .expect("own method completes");
        let inherited = items
            .iter()
            .position(|item| item.label == "to_json")
            .or_else(|| items.iter().position(|item| item.label == "to_string"));
        if let Some(inherited) = inherited {
            assert!(
                own < inherited,
                "own members come first: {:?}",
                labels(&items)
            );
        }
    }

    #[test]
    fn value_position_offers_locals_items_packages_and_keywords() {
        let test = CursorTest::new(
            r#"function helper(n: int) -> int throws never { n }

function f(seed: int) -> int throws never {
    let total = seed;
    to<[CURSOR]
}
"#,
        );
        let items = complete(&test);
        let labels = labels(&items);
        for expected in ["total", "seed", "helper", "baml", "let", "match"] {
            assert!(
                labels.contains(&expected),
                "value position should offer `{expected}`, got {labels:?}"
            );
        }
        let helper = items.iter().find(|item| item.label == "helper").unwrap();
        assert_eq!(helper.kind, CompletionKind::Function);
        assert_eq!(
            helper.insert,
            CompletionInsert::Snippet("helper($0)".to_string())
        );
        assert!(
            helper
                .detail
                .as_deref()
                .is_some_and(|detail| detail.contains("helper(n: int) -> int")),
            "got {:?}",
            helper.detail
        );
        assert_eq!(
            items.iter().find(|item| item.label == "baml").unwrap().kind,
            CompletionKind::Package
        );
    }

    #[test]
    fn a_shadowed_name_is_offered_once_as_the_binding_that_wins() {
        let test = CursorTest::new(
            r#"function f(x: int) -> int throws never {
    let x = 2;
    <[CURSOR]
}
"#,
        );
        let items = complete(&test);
        assert_eq!(
            items.iter().filter(|item| item.label == "x").count(),
            1,
            "the inner `let x` hides the parameter, so `x` is offered once"
        );
    }

    #[test]
    fn a_local_outranks_a_top_level_item() {
        let test = CursorTest::new(
            r#"function alpha() -> int throws never { 1 }

function f() -> int throws never {
    let beta = 1;
    <[CURSOR]
}
"#,
        );
        let items = complete(&test);
        let local = items.iter().position(|item| item.label == "beta").unwrap();
        let item = items.iter().position(|item| item.label == "alpha").unwrap();
        assert!(local < item, "locals first: {:?}", labels(&items));
    }

    #[test]
    fn an_argument_slot_offers_the_callees_named_parameters_first() {
        let test = CursorTest::new(
            r#"function search(query: string, limit: int = 10, strict: bool = false) -> int throws never {
    limit
}

function f() -> int throws never {
    search("cats", <[CURSOR])
}
"#,
        );
        let items = complete(&test);
        let labels = labels(&items);
        assert_eq!(
            &labels[..2],
            &["limit", "strict"],
            "the callee's kwargs lead the slot, got {labels:?}"
        );
        let limit = items.iter().find(|item| item.label == "limit").unwrap();
        assert_eq!(limit.kind, CompletionKind::Parameter);
        assert_eq!(
            limit.insert,
            CompletionInsert::Plain("limit = ".to_string()),
            "a named argument inserts its `=`, ready for the value"
        );
        assert_eq!(limit.detail.as_deref(), Some("int"));
        assert!(
            labels.contains(&"search"),
            "a slot still takes an expression: {labels:?}"
        );
    }

    #[test]
    fn an_argument_slot_hides_a_label_the_call_already_wrote() {
        let test = CursorTest::new(
            r#"function search(query: string, limit: int = 10, strict: bool = false) -> int throws never {
    limit
}

function f() -> int throws never {
    search("cats", limit = 5, <[CURSOR])
}
"#,
        );
        let labels = labels(&complete(&test))
            .into_iter()
            .map(str::to_string)
            .collect::<Vec<_>>();
        assert!(
            !labels.iter().any(|label| label == "limit"),
            "a label written once is spoken for: {labels:?}"
        );
        assert!(labels.iter().any(|label| label == "strict"), "{labels:?}");
    }

    #[test]
    fn the_value_of_a_named_argument_is_an_expression_not_another_label() {
        let test = CursorTest::new(
            r#"function search(query: string, limit: int = 10) -> int throws never { limit }

function f() -> int throws never {
    let cap = 3;
    search("cats", limit = <[CURSOR])
}
"#,
        );
        let labels = labels(&complete(&test))
            .into_iter()
            .map(str::to_string)
            .collect::<Vec<_>>();
        assert!(labels.iter().any(|label| label == "cap"), "{labels:?}");
        assert!(
            !labels.iter().any(|label| label == "limit"),
            "past the `=` the slot is a value: {labels:?}"
        );
    }

    #[test]
    fn an_object_literal_offers_the_classes_unwritten_fields() {
        let test = CursorTest::new(
            r#"class Point {
    /// Horizontal position.
    x: int
    y: int
}

function f() -> int throws never {
    let p = Point { x: 1, <[CURSOR] };
    p.x
}
"#,
        );
        let items = complete(&test);
        let labels = labels(&items);
        assert_eq!(labels, vec!["y"], "`x` is already written");
        let y = &items[0];
        assert_eq!(y.kind, CompletionKind::Field);
        assert_eq!(y.insert, CompletionInsert::Plain("y: ".to_string()));
        assert_eq!(y.detail.as_deref(), Some("int"));
    }

    #[test]
    fn an_object_literal_inside_an_argument_completes_its_own_fields() {
        let test = CursorTest::new(
            r#"class Point {
    x: int
    y: int
}

function take(p: Point, tag: string = "t") -> int throws never { p.x }

function f() -> int throws never {
    take(Point { <[CURSOR] })
}
"#,
        );
        let labels = labels(&complete(&test))
            .into_iter()
            .map(str::to_string)
            .collect::<Vec<_>>();
        assert_eq!(
            labels,
            vec!["x", "y"],
            "the innermost node wins — this is a field slot, not the call's"
        );
    }

    #[test]
    fn a_package_qualifier_offers_its_items_and_child_namespaces() {
        let test = CursorTest::new(
            r#"function f() -> int throws never {
    baml.<[CURSOR]
    0
}
"#,
        );
        let items = complete(&test);
        let labels = labels(&items)
            .into_iter()
            .map(str::to_string)
            .collect::<Vec<_>>();
        assert!(!items.is_empty(), "`baml.` reaches the package's surface");
        assert!(
            labels.iter().any(|label| label == "http"),
            "child namespaces qualify further: {:?}",
            &labels[..labels.len().min(12)]
        );
        let http = items.iter().find(|item| item.label == "http").unwrap();
        assert_eq!(http.kind, CompletionKind::Package);
    }

    #[test]
    fn a_namespace_qualifier_narrows_to_that_namespace() {
        let test = CursorTest::new(
            r#"function f() -> int throws never {
    baml.json.<[CURSOR]
    0
}
"#,
        );
        let labels = labels(&complete(&test))
            .into_iter()
            .map(str::to_string)
            .collect::<Vec<_>>();
        assert!(!labels.is_empty(), "`baml.json.` reaches the namespace");
        assert!(
            !labels.iter().any(|label| label == "http"),
            "a sibling namespace is not in it: {labels:?}"
        );
    }

    #[test]
    fn a_dependencys_items_are_offered_under_their_qualifier_not_bare() {
        // The language's rule: a bare name reaches what the file's own
        // namespace declares, and everything else is written qualified. The
        // list says the same thing — the package name, and the items one
        // qualifier along.
        let test = CursorTest::new(
            r#"class Point {
    x: int
}

function f() -> int throws never {
    <[CURSOR]
    0
}
"#,
        );
        let items = complete(&test);
        let bare: Vec<String> = labels(&items).into_iter().map(str::to_string).collect();
        assert!(
            bare.iter().any(|label| label == "Point"),
            "own items stay: {bare:?}"
        );
        assert!(
            bare.iter().any(|label| label == "baml"),
            "the qualifier is how you reach the rest: {bare:?}"
        );
        for stdlib in ["ToJson", "FromJson", "TaggedString", "AnyClass", "Summable"] {
            assert!(
                !bare.iter().any(|label| label == stdlib),
                "`{stdlib}` belongs under `baml.`, got {bare:?}"
            );
        }

        // And it is still there, one qualifier along.
        let qualified = CursorTest::new(
            r#"function f() -> int throws never {
    baml.<[CURSOR]
    0
}
"#,
        );
        let qualified_items = complete(&qualified);
        assert!(
            labels(&qualified_items).contains(&"ToJson"),
            "`baml.` reaches it"
        );
    }

    #[test]
    fn prose_is_not_code() {
        // Typing in a comment or a string is writing prose; a suggestion
        // list there is noise, and worse, it is noise that accepts on Tab.
        for (what, source) in [
            (
                "line comment",
                "function f() -> int throws never {\n    // note <[CURSOR]\n    0\n}\n",
            ),
            (
                "string literal",
                "function f() -> string throws never {\n    \"hello <[CURSOR]\"\n}\n",
            ),
            (
                "backtick prose",
                "function chat(msg: string) -> string {\n    `hello <[CURSOR] world`\n}\n",
            ),
        ] {
            let test = CursorTest::new(source);
            assert!(
                complete(&test).is_empty(),
                "{what} should stay quiet, got {:?}",
                labels(&complete(&test))
            );
        }
    }

    #[test]
    fn a_prompt_interpolation_is_code() {
        // The other half of the same rule: `${…}` inside a template IS an
        // expression, and completes like one — including its members.
        let values =
            CursorTest::new("function chat(msg: string) -> string {\n    `hi ${<[CURSOR]}`\n}\n");
        assert!(
            labels(&complete(&values)).contains(&"msg"),
            "the prompt's own parameter completes inside the hole"
        );

        let members = CursorTest::new(
            "function chat(msg: string) -> string {\n    `hi ${msg.<[CURSOR]}`\n}\n",
        );
        assert!(
            labels(&complete(&members)).contains(&"to_upper_case"),
            "and so do its members"
        );
    }

    #[test]
    fn a_member_access_written_across_lines_still_finds_its_receiver() {
        let test = CursorTest::new(
            r#"function f(s: string) -> int throws never {
    s
        .<[CURSOR]
    0
}
"#,
        );
        assert!(
            labels(&complete(&test)).contains(&"trim"),
            "only trivia separates the receiver from the dot"
        );
    }

    #[test]
    fn an_optional_chain_offers_the_payloads_members() {
        let optional = CursorTest::new(
            r#"function f(a: string?) -> int throws never {
    a?.<[CURSOR]
    0
}
"#,
        );
        assert!(
            labels(&complete(&optional)).contains(&"trim"),
            "`?.` reads a member of the non-null payload"
        );

        // The plain dot offers structural methods on the optional itself,
        // not the non-null payload's string methods.
        let plain = CursorTest::new(
            r#"function f(a: string?) -> int throws never {
    a.<[CURSOR]
    0
}
"#,
        );
        let items = complete(&plain);
        assert_eq!(
            labels(&items),
            vec!["eq", "hash", "neq", "to_json", "to_string"]
        );
        assert!(items.iter().all(|item| item.kind == CompletionKind::Method));
    }

    #[test]
    fn tuple_dot_offers_slots_with_their_types() {
        let test = CursorTest::new("function f(t: (int, string)) -> int { t.<[CURSOR] }\n");
        let items = complete(&test);
        for (label, detail) in [("0", "int"), ("1", "string")] {
            let item = items
                .iter()
                .find(|item| item.label == label)
                .expect("tuple slot offered");
            assert_eq!(item.detail.as_deref(), Some(detail));
        }
        assert!(!labels(&items).contains(&"2"));
    }

    #[test]
    fn tuple_union_offers_no_slots() {
        let test = CursorTest::new(
            "function f(t: (int, string) | (float, string)) -> int { t.<[CURSOR] }\n",
        );
        let items = complete(&test);
        assert!(
            items
                .iter()
                .all(|item| !item.label.chars().all(|c| c.is_ascii_digit()))
        );
    }

    #[test]
    fn optional_tuple_offers_payload_slots() {
        let test = CursorTest::new("function f(t: (int, string)?) -> int { t?.<[CURSOR] }\n");
        let items = complete(&test);
        assert!(["0", "1"].iter().all(|slot| labels(&items).contains(slot)));
    }

    #[test]
    fn chained_tuple_completion_offers_slots() {
        for source in [
            "function f(t: ((int, string), bool)) -> int { t.0.<[CURSOR] }\n",
            "function f(t: ((int, string), bool)) -> int { t.0.1<[CURSOR] }\n",
            "function f(t: ((int, string)?, bool)) -> int { t.0?.<[CURSOR] }\n",
        ] {
            let test = CursorTest::new(source);
            let items = complete(&test);
            for (label, detail) in [("0", "int"), ("1", "string")] {
                let item = items
                    .iter()
                    .find(|item| item.label == label)
                    .unwrap_or_else(|| {
                        panic!("missing slot {label} in {source}: {:?}", labels(&items))
                    });
                assert_eq!(item.detail.as_deref(), Some(detail));
                let fragment = &test.cursor.file.text(&test.db)[item.source_range];
                assert!(fragment.is_empty() || fragment == "1", "{fragment}");
            }
        }
    }

    #[test]
    fn a_field_type_is_a_type_position() {
        let test = CursorTest::new("class Foo {\n    bar: <[CURSOR]\n}\n");
        let items = complete(&test);
        let labels = labels(&items);
        // The class itself is legal (self-referential fields are types),
        // and so are builtins and package roots; values are not offered.
        for expected in ["Foo", "int", "baml"] {
            assert!(
                labels.contains(&expected),
                "missing `{expected}`: {labels:?}"
            );
        }
    }

    // ── The type rung: statics, UFCS, and what a type is NOT ────────────────

    #[test]
    fn a_type_qualifier_offers_statics_and_instance_methods() {
        let test = CursorTest::new(
            r#"function f() -> int {
    let a = baml.iter.Range.<[CURSOR]
    0
}
"#,
        );
        let items = complete(&test);
        let labels = labels(&items);
        // `new` has no `self`: it is reached HERE and nowhere else.
        assert!(
            labels.contains(&"new"),
            "statics belong to the type: {labels:?}"
        );
        // `next` has one: UFCS makes the receiver an argument, so the type
        // reaches it too (`Range.next(r)` is `r.next()`).
        assert!(
            labels.contains(&"next"),
            "UFCS reaches instance methods: {labels:?}"
        );
    }

    #[test]
    fn a_type_qualifier_offers_no_fields() {
        let test = CursorTest::new(
            r#"class Point {
    x: int

    function origin() -> int throws never { 0 }
    function norm(self) -> int throws never { self.x }
}

function f() -> int {
    let a = Point.<[CURSOR]
    0
}
"#,
        );
        let items = complete(&test);
        let labels = labels(&items);
        // UFCS turns a `self` receiver into an argument; a field has no
        // argument to become, and `Point.x` is `unresolved name`.
        assert!(
            !labels.contains(&"x"),
            "a field is not a member of the type: {labels:?}"
        );
        assert!(
            labels.contains(&"origin") && labels.contains(&"norm"),
            "{labels:?}"
        );
    }

    #[test]
    fn an_enum_type_offers_its_variants() {
        let test = CursorTest::new(
            r#"enum Status { Active Done }

function f() -> int {
    let a = Status.<[CURSOR]
    0
}
"#,
        );
        let items = complete(&test);
        assert_eq!(
            labels(&items),
            vec![
                "Active",
                "Done",
                "eq",
                "from_json",
                "hash",
                "neq",
                "to_json",
                "to_string",
                "type",
            ]
        );
        for item in &items {
            assert_eq!(
                item.kind,
                match item.label.as_str() {
                    "Active" | "Done" => CompletionKind::EnumVariant,
                    _ => CompletionKind::Method,
                },
                "variants and structural methods retain their own completion kinds"
            );
        }
    }

    #[test]
    fn hash_completion_follows_universal_equals() {
        let structural = CursorTest::new(
            r#"class Key { id: int }
function f(value: Key) -> void {
    value.<[CURSOR]
}
"#,
        );
        assert!(labels(&complete(&structural)).contains(&"hash"));

        // `hash` is part of universal `baml.ops.Equals`, so classes with an
        // explicit `implements baml.ops.Equals` block also offer `hash`.
        let custom_equals = CursorTest::new(
            r#"class Key {
    id: int
    implements baml.ops.Equals {
        function eq(self, other: Self) -> bool throws never { self.id == other.id }
        function hash(self, state: baml.hash.Hasher) -> void throws never { self.id.hash(state) }
    }
}
function f(value: Key) -> void {
    value.<[CURSOR]
}
"#,
        );
        let items = complete(&custom_equals);
        assert!(labels(&items).contains(&"hash"));
        assert!(labels(&items).contains(&"eq"));
        assert!(labels(&items).contains(&"to_string"));
    }

    #[test]
    fn an_enum_type_offers_its_impl_methods() {
        // An enum is a concrete type like any other: it cannot carry an
        // in-body block, but in-body is not special — the methods its impls
        // provide are members, reached through the type like a class's.
        let test = CursorTest::new(
            r#"enum Status { Active Done }

interface Named {
    function label(self) -> string throws never
}

implement Named for Status {
    function label(self) -> string throws never {
        return "status"
    }
}

function f() -> int {
    let a = Status.<[CURSOR]
    0
}
"#,
        );
        let items = complete(&test);
        let labels = labels(&items);
        assert!(
            labels.contains(&"Active") && labels.contains(&"label"),
            "an enum's members are its variants AND its impl-provided methods: {labels:?}"
        );
    }

    #[test]
    fn a_value_receiver_never_offers_a_static() {
        let test = CursorTest::new(
            r#"function f(n: int) -> int {
    let a = n.<[CURSOR]
    0
}
"#,
        );
        let items = complete(&test);
        let labels = labels(&items);
        assert!(
            labels.contains(&"abs"),
            "instance methods are reached here: {labels:?}"
        );
        // The checker rejects `n.max_value()` ("no `self` receiver, so it
        // cannot be called on a value"), so offering it would propose a
        // call that cannot compile.
        assert!(
            !labels.contains(&"max_value"),
            "a static is reached through the type, not a value: {labels:?}"
        );
    }

    #[test]
    fn the_two_rungs_render_the_self_receiver_differently() {
        let through_value = CursorTest::new(
            r#"function f(n: int) -> int {
    let a = n.<[CURSOR]
    0
}
"#,
        );
        let through_type = CursorTest::new(
            r#"function f() -> int {
    let a = int.<[CURSOR]
    0
}
"#,
        );
        let detail = |test: &CursorTest, name: &str| {
            complete(test)
                .into_iter()
                .find(|item| item.label == name)
                .and_then(|item| item.detail)
                .unwrap_or_else(|| unreachable!("`{name}` is offered on an int"))
        };
        // BUG: `Self` should read as `int` on both rungs. `clamp` comes from
        // `baml.ops.Compare`'s defaults rather than `class Int`, so it is
        // declared in terms of `Self`, and the renderer has no receiver to
        // substitute: `render::member` calls `resolved_function_sig_parts(db,
        // function, None)`, and `MemberCandidate` carries no substituted
        // signature. Both halves the substitution needs are already known
        // where candidates are enumerated (the receiver and the realized
        // `MemberSource::Interface`), and `FnSigParts` already has the
        // `SigSlot::Resolved` variants the mounted-function path fills.
        // Pinned as rendered so the rung DIFFERENCE stays covered; restore
        // `int` with that fix.

        // The reader already wrote the receiver, so it is not a parameter
        // they still have to pass.
        assert_eq!(
            detail(&through_value, "clamp"),
            "function clamp(min: Self, max: Self) -> Self throws never"
        );
        // Through the type it is the first argument, and reads like one.
        assert_eq!(
            detail(&through_type, "clamp"),
            "function clamp(self, min: Self, max: Self) -> Self throws never"
        );
    }

    #[test]
    fn a_package_qualifier_hides_only_the_carriers_with_another_spelling() {
        let test = CursorTest::new(
            r#"function f() -> int {
    let a = baml.<[CURSOR]
    0
}
"#,
        );
        let items = complete(&test);
        let labels = labels(&items);
        // `baml.Int` is where `int`'s methods live, and `int` is how it is
        // written. Listing the carrier teaches a spelling nobody uses.
        for carrier in [
            "Int",
            "Bigint",
            "Float",
            "String",
            "Bool",
            "Null",
            "Uint8Array",
        ] {
            assert!(
                !labels.contains(&carrier),
                "`{carrier}` is reached as its alias, not by its carrier path: {labels:?}"
            );
        }
        // The containers have no such alias: neither `int[].filled` nor
        // `map<string, int>.of` parses, so hiding the carrier would leave
        // their statics with no spelling at all.
        for carrier in ["Array", "Map"] {
            assert!(
                labels.contains(&carrier),
                "`baml.{carrier}` is the only handle on its statics: {labels:?}"
            );
        }
        assert!(
            labels.contains(&"iter") && labels.contains(&"Sortable"),
            "the namespace's own items and children still come back: {labels:?}"
        );
    }

    /// `reflect.Type`'s class name IS the builtin's canonical spelling
    /// (`TYPE_SYSTEM.md`), not a stand-in for one, so the carrier rule must
    /// not reach it — there is nothing else to write.
    /// `image`, `audio`, `video` and `pdf` name the ordinary classes
    /// `baml.media.Image` and the rest, so both spellings are offered.
    #[test]
    fn media_classes_are_offered_under_their_path_and_their_alias() {
        const ALIASES: [&str; 4] = ["image", "audio", "video", "pdf"];

        let carrier_path =
            CursorTest::new("function f() -> int {\n    let a = baml.media.<[CURSOR]\n    0\n}\n");
        let under_media = complete(&carrier_path);
        let offered = labels(&under_media);
        for class in ["Image", "Audio", "Video", "Pdf"] {
            assert!(
                offered.contains(&class),
                "`{class}` is a class: {offered:?}"
            );
        }

        for source in [
            // A type position...
            "function f(a: <[CURSOR]) -> int throws never { 0 }\n",
            // ...and a value position, where the alias roots
            // `image.from_base64(..)`.
            "function f() -> int {\n    let a = <[CURSOR]\n    0\n}\n",
        ] {
            let test = CursorTest::new(source);
            let items = complete(&test);
            let offered = labels(&items);
            for alias in ALIASES {
                assert!(
                    offered.contains(&alias),
                    "`{alias}` is the spelling the reader needs: {offered:?}"
                );
            }
        }
    }

    #[test]
    fn a_self_spelled_builtin_is_offered_under_its_own_path() {
        for (source, expected) in [
            (
                "function f() -> int {\n    let a = reflect.<[CURSOR]\n    0\n}\n",
                "Type",
            ),
            (
                "function f(a: reflect.<[CURSOR]) -> int throws never { 0 }\n",
                "Type",
            ),
            (
                "function f() -> int {\n    let a = baml.future.<[CURSOR]\n    0\n}\n",
                "Future",
            ),
        ] {
            let test = CursorTest::new(source);
            let items = complete(&test);
            let labels = labels(&items);
            assert!(
                labels.contains(&expected),
                "`{expected}` has no spelling but its own path: {labels:?}"
            );
        }
    }

    #[test]
    fn value_position_offers_builtin_aliases_as_qualifiers() {
        let test = CursorTest::new("function f() -> int {\n    let a = <[CURSOR]\n    0\n}\n");
        let items = complete(&test);
        let int_item = items
            .iter()
            .find(|item| item.label == "int")
            .unwrap_or_else(|| unreachable!("`int` roots `int.max_value()` and is offered"));
        assert_eq!(int_item.kind, CompletionKind::BuiltinType);
    }

    // ── Type positions (C3) ─────────────────────────────────────────────────

    #[test]
    fn a_type_annotation_offers_types_not_values() {
        let test = CursorTest::new(
            r#"class Point { x: int }

function helper() -> int throws never { 0 }

function f() -> int {
    let seed = 3;
    let x: <[CURSOR]
    0
}
"#,
        );
        let items = complete(&test);
        let labels = labels(&items);
        for expected in ["Point", "int", "string", "json", "baml"] {
            assert!(
                labels.contains(&expected),
                "missing `{expected}`: {labels:?}"
            );
        }
        // What resolves as a VALUE does not resolve as a type.
        for absent in ["helper", "seed", "let", "return"] {
            assert!(
                !labels.contains(&absent),
                "`{absent}` is not a type: {labels:?}"
            );
        }
    }

    #[test]
    fn a_match_arm_is_a_type_position() {
        // A pattern IS a type (BEP-015); this position used to offer value
        // completions — locals and functions the checker would reject.
        let test = CursorTest::new(
            r#"class Circle { r: int }

function f(x: int | Circle) -> int {
    let seed = 3;
    match (x) {
        <[CURSOR]
    }
}
"#,
        );
        let items = complete(&test);
        let labels = labels(&items);
        assert!(
            labels.contains(&"Circle") && labels.contains(&"int"),
            "{labels:?}"
        );
        assert!(
            !labels.contains(&"seed"),
            "locals are not patterns: {labels:?}"
        );
    }

    #[test]
    fn a_generic_parameter_completes_in_type_positions() {
        let test = CursorTest::new(
            r#"function pick<Elem>(xs: Elem[], fallback: <[CURSOR]) -> Elem {
    fallback
}
"#,
        );
        let items = complete(&test);
        let elem = items
            .iter()
            .find(|item| item.label == "Elem")
            .unwrap_or_else(|| unreachable!("the enclosing function's parameter is in scope"));
        assert_eq!(elem.kind, CompletionKind::TypeParam);
        // Local-analogue ranking: the declared parameter outranks package
        // types and builtins.
        assert_eq!(items.first().map(|item| item.label.as_str()), Some("Elem"));
    }

    #[test]
    fn a_qualified_type_position_reaches_only_types() {
        let test = CursorTest::new(
            r#"function f() -> int {
    let x: baml.<[CURSOR]
    0
}
"#,
        );
        let items = complete(&test);
        assert!(!items.is_empty());
        for item in &items {
            assert!(
                matches!(
                    item.kind,
                    CompletionKind::Class
                        | CompletionKind::Enum
                        | CompletionKind::Interface
                        | CompletionKind::TypeAlias
                        | CompletionKind::Package
                ),
                "`{}` ({:?}) is not writable as a type",
                item.label,
                item.kind
            );
        }
    }

    #[test]
    fn an_enum_qualifier_in_a_pattern_offers_its_variants() {
        let test = CursorTest::new(
            r#"enum Status { Active Done }

function f(s: Status) -> int {
    match (s) {
        Status.<[CURSOR]
    }
}
"#,
        );
        let items = complete(&test);
        assert_eq!(
            labels(&items),
            vec!["Active", "Done"],
            "variants and nothing else"
        );
        assert!(
            items
                .iter()
                .all(|item| item.kind == CompletionKind::EnumVariant)
        );
    }

    #[test]
    fn intrinsics_are_offered_in_type_positions() {
        // `void` is offered EVERYWHERE a type can be written (ruling
        // 2026-08-25, superseding return-slots-only): `spawn` of a void
        // function makes `Future<void, E>` real, so `void` flows into
        // generic arguments and a slot restriction has no clean boundary.
        let annot = CursorTest::new("function f() -> int {\n    let x: <[CURSOR]\n    0\n}\n");
        let items = complete(&annot);
        let labels = labels(&items);
        for intrinsic in ["void", "never", "unknown"] {
            assert!(
                labels.contains(&intrinsic),
                "missing `{intrinsic}`: {labels:?}"
            );
        }
    }

    #[test]
    fn a_throws_clause_offers_types() {
        let test = CursorTest::new(
            r#"class MyError { message: string }

function f() -> int throws <[CURSOR]
"#,
        );
        let items = complete(&test);
        let labels = labels(&items);
        assert!(
            labels.contains(&"MyError") && labels.contains(&"baml"),
            "{labels:?}"
        );
    }

    // ── Item positions and attributes (C4) ──────────────────────────────────

    #[test]
    fn top_level_offers_declaration_keywords() {
        let test = CursorTest::new("<[CURSOR]\n\nclass Later {\n    x: int\n}\n");
        let items = complete(&test);
        let labels = labels(&items);
        for keyword in [
            "class",
            "function",
            "enum",
            "interface",
            "type",
            "test",
            "const",
        ] {
            assert!(labels.contains(&keyword), "missing `{keyword}`: {labels:?}");
        }
        // Expression keywords and names do not open a declaration, and a
        // global is declared with `const`, never `let`.
        for absent in ["return", "await", "Later", "let"] {
            assert!(
                !labels.contains(&absent),
                "`{absent}` is not an item: {labels:?}"
            );
        }
        let class = items.iter().find(|item| item.label == "class").unwrap();
        assert_eq!(class.kind, CompletionKind::Keyword);
        // Accepting a declaration writes its skeleton with tab stops; the
        // plain-text downgrade collapses to `class Name { }`-shaped text
        // for clients without snippet support.
        assert_eq!(
            class.insert,
            CompletionInsert::Snippet("class ${1:Name} {\n\t$0\n}".to_string())
        );
        let test_item = items.iter().find(|item| item.label == "test").unwrap();
        assert_eq!(
            test_item.insert,
            CompletionInsert::Snippet("test \"${1:name}\" {\n\t$0\n}".to_string())
        );
        let global = items.iter().find(|item| item.label == "const").unwrap();
        assert_eq!(
            global.insert,
            CompletionInsert::Snippet("const ${1:name} = $0;".to_string())
        );
    }

    #[test]
    fn class_and_interface_bodies_offer_their_own_vocabulary() {
        let class = CursorTest::new("class C {\n    x: int\n    <[CURSOR]\n}\n");
        let items = complete(&class);
        let labels_class = labels(&items);
        assert!(
            labels_class.contains(&"function") && labels_class.contains(&"implements"),
            "{labels_class:?}"
        );
        assert!(
            !labels_class.contains(&"class"),
            "no nested classes: {labels_class:?}"
        );

        let iface = CursorTest::new("interface I {\n    f: int\n    <[CURSOR]\n}\n");
        let items = complete(&iface);
        let labels_iface = labels(&items);
        assert!(
            labels_iface.contains(&"function") && labels_iface.contains(&"type"),
            "associated types and methods: {labels_iface:?}"
        );
        // The interface method skeleton is the bodyless required form and
        // spells `throws` — interface signatures must declare one (E0170),
        // so the snippet teaches the rule.
        let function = items.iter().find(|item| item.label == "function").unwrap();
        assert_eq!(
            function.insert,
            CompletionInsert::Snippet(
                "function ${1:name}(${2:self}) -> $3 throws ${4:never}".to_string()
            )
        );
    }

    #[test]
    fn attribute_position_offers_the_compilers_names() {
        let test = CursorTest::new("class C {\n    @<[CURSOR]\n    x: int\n}\n");
        let items = complete(&test);
        let labels = labels(&items);
        for name in [
            "sap.Alias",
            "sap.Description",
            "sap.Skip",
            "sap.stream.Done",
            "sap.stream.MustExist",
            "baml.json.Rename",
            "baml.json.Flatten",
            "baml.json.Fallback",
            "trace.Redact",
        ] {
            assert!(labels.contains(&name), "missing `{name}`: {labels:?}");
        }
        assert!(
            items
                .iter()
                .all(|item| item.kind == CompletionKind::Attribute)
        );
    }

    #[test]
    fn an_attribute_position_offers_only_what_has_meaning_there() {
        // The menu is the schema table filtered to the position: the
        // streaming tags belong to class fields and classes, `sap.Skip` to
        // members, and an interface, its fields, and a function take none.
        let cases: [(&str, &[&str]); 6] = [
            (
                "enum E {\n    @<[CURSOR]\n    A\n}\n",
                &[
                    "baml.json.Rename",
                    "sap.Alias",
                    "sap.Description",
                    "sap.Skip",
                ],
            ),
            (
                "@<[CURSOR]\nclass C {\n    x: int\n}\n",
                &[
                    "baml.json.OmitNulls",
                    "sap.Alias",
                    "sap.Description",
                    "sap.stream.Done",
                    "trace.Redact",
                ],
            ),
            (
                "@<[CURSOR]\nenum E {\n    A\n}\n",
                &["sap.Alias", "sap.Description"],
            ),
            ("interface I {\n    @<[CURSOR]\n    x: int\n}\n", &[]),
            ("@<[CURSOR]\ninterface I {\n}\n", &[]),
            ("@<[CURSOR]\nfunction f() -> int {\n    1\n}\n", &[]),
        ];
        for (source, expected) in cases {
            let test = CursorTest::new(source);
            let items = complete(&test);
            let mut labels = labels(&items);
            labels.sort_unstable();
            assert_eq!(labels, expected, "in {source:?}");
        }
    }

    #[test]
    fn an_attribute_before_nothing_yet_is_completed_too() {
        // Attributes are written first: the member or class comes next.
        let labels_in = |source: &str| {
            let test = CursorTest::new(source);
            let mut labels: Vec<String> = complete(&test)
                .iter()
                .map(|item| item.label.clone())
                .collect();
            labels.sort_unstable();
            labels
        };
        let field = labels_in("class C {\n    @<[CURSOR]\n    x: int\n}\n");
        assert!(!field.is_empty());
        assert_eq!(
            labels_in("class C {\n    x: int\n    @<[CURSOR]\n}\n"),
            field
        );
        assert_eq!(
            labels_in("class C {\n    x: int\n    @sap.<[CURSOR]\n}\n"),
            field
        );
        // At the top level that may be a class, an enum or a function, so a
        // tag for any of them is offered, once.
        let tags = r#"
class ForClass {
    implements reflect.Tag {}
    implements reflect.ClassTag {
        function build_tag() -> Self throws never { ForClass {} }
    }
}
class ForEnum {
    implements reflect.Tag {}
    implements reflect.EnumTag {
        function build_tag() -> Self throws never { ForEnum {} }
    }
}
class ForFunction {
    implements reflect.Tag {}
    implements reflect.FunctionTag {
        function build_tag() -> Self throws never { ForFunction {} }
    }
}
"#;
        let mut either = labels_in(&format!("{tags}@<[CURSOR]\nclass C {{}}\n"));
        assert!(either.contains(&"ForClass".to_string()));
        either.extend(labels_in(&format!("{tags}@<[CURSOR]\nenum E {{ A }}\n")));
        assert!(either.contains(&"ForEnum".to_string()));
        let function = labels_in(&format!("{tags}@<[CURSOR]\nfunction f() -> int {{ 1 }}\n"));
        assert!(function.contains(&"ForFunction".to_string()));
        assert!(!function.contains(&"ForClass".to_string()));
        assert_eq!(
            labels_in(&format!(
                "{tags}class C {{\n    @<[CURSOR]\n    function m(self) -> int {{ 1 }}\n}}\n"
            )),
            function
        );
        either.extend(function);
        either.sort_unstable();
        either.dedup();
        assert_eq!(labels_in(&format!("{tags}@<[CURSOR]\n")), either);
    }

    #[test]
    fn only_an_attributes_name_is_completed_with_tags() {
        let offers_tags = |source: &str| {
            complete(&CursorTest::new(source))
                .iter()
                .any(|item| item.kind == CompletionKind::Attribute)
        };
        // An attribute's arguments are completed as expressions.
        for source in [
            "class C {\n    @sap.Alias(<[CURSOR])\n    x: int\n}\n",
            "class C {\n    @sap.Alias(na<[CURSOR])\n    x: int\n}\n",
            "class C {\n    @sap.Alias(name = <[CURSOR])\n    x: int\n}\n",
            "@tag(na<[CURSOR])\nclass C {}\n",
            // The attribute annotates nothing yet.
            "@tag(na<[CURSOR])\n",
            "@tag(<[CURSOR])\n",
            "@a.b(1, [f(2), na<[CURSOR]])\n",
            "class C {\n    x: int\n    @tag(na<[CURSOR])\n}\n",
            "enum E {\n    A\n    @tag(na<[CURSOR])\n}\n",
        ] {
            // Before it, so that the attribute stays on nothing.
            let source = format!("function nameless() -> int {{ 1 }}\n{source}");
            assert!(!offers_tags(&source), "in {source:?}");
            let items = complete(&CursorTest::new(&source));
            assert!(
                items.iter().any(|item| item.label == "nameless"),
                "in {source:?}: {:?}",
                labels(&items)
            );
        }
        for source in [
            // Arguments with nothing to complete.
            "class C {\n    @tag(C { x: na<[CURSOR] })\n    x: int\n}\n",
            "class C {\n    @tag(a.<[CURSOR])\n    x: int\n}\n",
            "@tag(C { x: na<[CURSOR] })\n",
            // A tag after its field, which must come before it.
            "class C { x: int @<[CURSOR] }\n",
            "class C { x: int @sap.<[CURSOR] }\n",
            "class C { x: int @sap.stream.<[CURSOR] }\n",
            "enum E { A @sap.<[CURSOR] }\n",
            "@.<[CURSOR]\n",
        ] {
            let items = complete(&CursorTest::new(source));
            assert!(items.is_empty(), "in {source:?}: {:?}", labels(&items));
        }
        for source in [
            "@sa<[CURSOR]\n",
            "@sap.Skip @<[CURSOR]\nclass C {}\n",
            "class C {\n    @sa<[CURSOR](name = \"y\")\n    x: int\n}\n",
            "class C {\n    @sap.Skip @<[CURSOR] x: int\n}\n",
        ] {
            assert!(offers_tags(source), "in {source:?}");
        }
    }

    #[test]
    fn a_dotted_attribute_fragment_replaces_the_whole_name() {
        // `@sap.stream.⎸` is ONE dotted attribute name: accepting `sap.stream.Done`
        // must replace `sap.stream.` too, not splice `sap.stream.sap.stream.Done`.
        let test = CursorTest::new("class C {\n    @sap.stream.<[CURSOR]\n    x: int\n}\n");
        let items = complete(&test);
        let done = items
            .iter()
            .find(|item| item.label == "sap.stream.Done")
            .unwrap_or_else(|| unreachable!("the dotted names are offered"));
        let text = test.cursor.file.text(&test.db);
        assert_eq!(&text[done.source_range], "sap.stream.");
    }

    #[test]
    fn user_defined_tag_classes_complete_by_position_interface() {
        let field_test = CursorTest::new(
            r#"
class MyFieldTag {
    implements reflect.Tag {}
    implements reflect.FieldTag {
        function build_tag() -> Self throws never {
            MyFieldTag {}
        }
    }
}

class MyClassTag {
    implements reflect.Tag {}
    implements reflect.ClassTag {
        function build_tag() -> Self throws never {
            MyClassTag {}
        }
    }
}

class PlainClass {
    x: int,
}

class User {
    @<[CURSOR]
    name: string
}
"#,
        );
        let field_items = complete(&field_test);
        let field_labels = labels(&field_items);
        assert!(
            field_labels.contains(&"MyFieldTag"),
            "user-defined FieldTag should appear in `@` completions: {field_labels:?}"
        );
        assert!(
            !field_labels.contains(&"MyClassTag"),
            "ClassTag must not appear in field `@` completions: {field_labels:?}"
        );
        assert!(
            !field_labels.contains(&"PlainClass"),
            "non-tag class must not appear in `@` completions: {field_labels:?}"
        );

        let class_test = CursorTest::new(
            r#"
class MyFieldTag {
    implements reflect.Tag {}
    implements reflect.FieldTag {
        function build_tag() -> Self throws never {
            MyFieldTag {}
        }
    }
}

class MyClassTag {
    implements reflect.Tag {}
    implements reflect.ClassTag {
        function build_tag() -> Self throws never {
            MyClassTag {}
        }
    }
}

@<[CURSOR]
class User {
    name: string,
}
"#,
        );
        let class_items = complete(&class_test);
        let class_labels = labels(&class_items);
        assert!(
            class_labels.contains(&"MyClassTag"),
            "user-defined ClassTag should appear in class `@` completions: {class_labels:?}"
        );
        assert!(
            !class_labels.contains(&"MyFieldTag"),
            "FieldTag must not appear in class `@` completions: {class_labels:?}"
        );
    }

    #[test]
    fn an_enum_body_offers_nothing() {
        // Variant names are the reader's own; there is nothing to offer.
        let test = CursorTest::new("enum E {\n    A\n    <[CURSOR]\n}\n");
        assert!(complete(&test).is_empty());
    }

    /// Until BAML has `public`/`private`, a leading `_` is how the stdlib
    /// marks a helper as its own business. The tests below are the rule's
    /// two halves: the stdlib's internals stay out of the list, and
    /// everything in the reader's own source — or asked for by name —
    /// stays in.
    #[test]
    fn the_stdlibs_internal_members_are_not_offered() {
        let test = CursorTest::new(
            r#"function f() -> int throws never {
    let t = int.type();
    t.<[CURSOR]
    0
}
"#,
        );
        let labels = labels(&complete(&test))
            .into_iter()
            .map(str::to_string)
            .collect::<Vec<_>>();
        assert!(!labels.is_empty(), "the receiver still offers its surface");
        assert!(
            !labels.iter().any(|label| label.starts_with('_')),
            "`reflect.Type`'s internals are the stdlib's business, got {labels:?}"
        );
    }

    #[test]
    fn a_typed_underscore_asks_for_the_internals() {
        let test = CursorTest::new(
            r#"function f() -> int throws never {
    let t = int.type();
    t._<[CURSOR]
    0
}
"#,
        );
        let items = complete(&test);
        let internal = items
            .iter()
            .find(|item| item.label == "_to_string_impl")
            .unwrap_or_else(|| {
                unreachable!(
                    "a typed `_` brings the internals back, got {:?}",
                    labels(&items)
                )
            });
        // The `_` the reader typed is part of what an accepted item
        // replaces, or the insert would read `t.__to_string_impl`.
        assert_eq!(
            &test.cursor.file.text(&test.db)[internal.source_range],
            "_",
            "the accepted item replaces the typed fragment"
        );
    }

    #[test]
    fn the_stdlibs_internal_items_are_not_offered_under_its_qualifier() {
        let hidden = CursorTest::new(
            r#"function f() -> int throws never {
    baml.time.<[CURSOR]
    0
}
"#,
        );
        let hidden_labels = labels(&complete(&hidden))
            .into_iter()
            .map(str::to_string)
            .collect::<Vec<_>>();
        assert!(hidden_labels.iter().any(|label| label == "Instant"));
        assert!(
            !hidden_labels.iter().any(|label| label.starts_with('_')),
            "`baml.time`'s helpers are the stdlib's own, got {hidden_labels:?}"
        );

        let asked = CursorTest::new(
            r#"function f() -> int throws never {
    baml.time._<[CURSOR]
    0
}
"#,
        );
        let asked_items = complete(&asked);
        let asked_labels = labels(&asked_items);
        assert!(
            asked_labels.contains(&"_tz_offset_at"),
            "a typed `_` reaches them, got {asked_labels:?}"
        );
    }

    #[test]
    fn a_type_qualifier_hides_the_stdlibs_internal_statics() {
        let test = CursorTest::new(
            r#"function f() -> int throws never {
    int.<[CURSOR]
    0
}
"#,
        );
        let items = complete(&test);
        let labels = labels(&items);
        assert!(labels.contains(&"max_value"), "got {labels:?}");
        assert!(
            !labels.iter().any(|label| label.starts_with('_')),
            "the UFCS rung reads the same convention, got {labels:?}"
        );
    }

    #[test]
    fn the_readers_own_internals_are_always_offered() {
        // The reader's own source, so the convention has nothing to hide:
        // a member through a dot, a top-level item, and a local.
        let test = CursorTest::new(
            r#"class Point {
    x: int

    function _norm(self) -> int throws never { self.x }
}

function f(p: Point) -> int throws never {
    p.<[CURSOR]
    0
}
"#,
        );
        let dotted = complete(&test);
        let dotted_labels = labels(&dotted);
        assert!(dotted_labels.contains(&"_norm"), "got {dotted_labels:?}");

        let bare = CursorTest::new(
            r#"function _helper() -> int throws never { 1 }

function f() -> int throws never {
    let _seen = 1;
    <[CURSOR]
    0
}
"#,
        );
        let bare_items = complete(&bare);
        let bare_labels = labels(&bare_items);
        assert!(
            bare_labels.contains(&"_helper"),
            "own item: {bare_labels:?}"
        );
        assert!(bare_labels.contains(&"_seen"), "own local: {bare_labels:?}");
    }
}
