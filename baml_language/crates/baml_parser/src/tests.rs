use std::fmt::Write as _;

use baml_syntax::token::{TokenIdx, TokenKind};

use crate::parse;

fn tree(text: &str) -> String {
    let parse = parse(text);
    let mut out = parse.tree.debug_tree();
    if !parse.errors.is_empty() {
        out.push_str("---\n");
        for error in &parse.errors {
            let _ = writeln!(out, "{error:?}");
        }
    }
    out
}

#[test]
fn smoke() {
    let text = "class Foo { x: int }";
    let parse = parse(text);
    assert!(parse.errors.is_empty(), "{:?}", parse.errors);
    assert_eq!(
        parse
            .tree
            .list(parse.tree.get(parse.tree.root()).items)
            .len(),
        1
    );
    insta::assert_snapshot!(tree(text));
}

#[test]
#[ignore = "manual tool: set BAML_PARSE_DUMP=<file> and run with `--ignored --nocapture` (nextest: `--run-ignored all --no-capture`)"]
fn dump() {
    let path =
        baml_env::os_var("BAML_PARSE_DUMP").expect("BAML_PARSE_DUMP names the file to parse");
    let text = std::fs::read_to_string(&path).expect("readable file");
    #[expect(clippy::print_stdout, reason = "a manual dump tool")]
    {
        println!("{}", tree(&text));
    }
}

#[test]
fn function_with_attributes() {
    insta::assert_snapshot!(tree(
        "@trace(\"x\")\nfunction Classify(text: string, n: int = 3) -> Category throws Err {\n  \"Hello\"\n}\n"
    ));
}

#[test]
fn function_with_expression_body() {
    insta::assert_snapshot!(tree("function f<T>(x: T) -> T { x }"));
}

#[test]
fn interface_with_signatures_and_implements_for() {
    insta::assert_snapshot!(tree(
        "interface Named<T> requires Show {\n  type Item extends Bound = int,\n  function name(self) -> string;\n  label: string\n}\nimplements Named<int> for Foo {\n  type Item = int\n  name as label,\n  function name(self) -> string { \"\" }\n}\n"
    ));
}

#[test]
fn enum_with_attributes() {
    insta::assert_snapshot!(tree(
        "@alias(\"e\")\nenum E {\n  @alias(\"a\") @proto.Field(number = 1, packed = true)\n  A,\n  @baml.json.Flatten()\n  B,\n  @baml.json.Rename(key = \"c\")\n  C;\n}"
    ));
}

#[test]
fn structural_types() {
    insta::assert_snapshot!(tree(
        "type T = (a: int, b?: string) -> map<string, int[]?> | \"lit\" | -1 | (Base as Iface).Item;\nclass C {\n  f: (A | B)[]\n}"
    ));
}

#[test]
fn invalid_items_and_recovery() {
    insta::assert_snapshot!(tree("classs Oops { a: int }\ntyppe Two = int\n"));
}

#[test]
fn missing_pieces_are_reported_once() {
    insta::assert_snapshot!(tree(
        "function (x) -> {\nclass {\nenum E { A int | string }\n"
    ));
}

#[test]
fn hash_line_comments_parse_as_ordinary_comments() {
    let parsed = parse(
        "//# before function\nfunction f() -> int {\n  //# inside block\n  1\n}\n//# before class\nclass C {\n  //# inside class\n  a: int\n}\n//# before second function\nfunction g() -> int {\n  //# inside second function\n  \"y\"\n}\n",
    );
    assert!(
        parsed.errors.is_empty(),
        "unexpected parse errors: {:?}",
        parsed.errors
    );
}

#[test]
fn prefix_operators_bind_above_binary_operators() {
    insta::assert_snapshot!(tree(
        "function f(a: int, b: int) -> int { -a * b + -a.b() }"
    ));
}

#[test]
fn there_are_no_increment_operators() {
    insta::assert_snapshot!(tree(
        "function f(x: int) -> int {\n  own a = --x;\n  own b = ++x;\n  a\n}\n"
    ));
}

#[test]
fn a_line_opening_minus_subtracts_unless_glued() {
    for (name, body) in [
        ("blank", "a\n  - 1"),
        ("line_break", "a\n  -\n  1"),
        ("trailing_blank", "a\n  - \n  1"),
        ("comment", "a\n  -//c\n  1"),
        ("glued", "a\n  -1"),
    ] {
        insta::assert_snapshot!(
            format!("line_opening_minus_{name}"),
            tree(&format!("function f(a: int) -> int {{\n  {body}\n}}\n"))
        );
    }
}

#[test]
fn a_c_style_for_header_demands_both_semicolons() {
    insta::assert_snapshot!(tree(
        "function f() -> int {\n  for (own i = 0 i < 3; i += 1) {}\n  for (own i = 0; i < 3 i += 1) {}\n  for (;;) {}\n  0\n}\n"
    ));
}

#[test]
fn a_comparison_inside_a_parenthesised_argument_is_not_a_generic() {
    insta::assert_snapshot!(tree(
        "function f(a: int, b: int, c: int, d: int) -> bool {\n  g((a < b), (c > (d)))\n}\n"
    ));
    insta::assert_snapshot!(tree(
        "function f() -> int {\n  h<(a: int) -> int>(x) + k<int[]>()\n}\n"
    ));
}

#[test]
fn a_quoted_object_key_is_an_error_at_the_key() {
    insta::assert_snapshot!(tree(
        "function f() -> Foo {\n  own s = Foo { \"a\": 1, b: 2, `c`: 3 };\n  s\n}\n"
    ));
}

#[test]
fn zero_progress_shapes_terminate() {
    insta::assert_snapshot!(tree(
        "function f() -> int {\n  own m = map { < };\n  own o = Foo { catch_all_panics a: 1 };\n  x catch (e) { - => 1 }\n}\nclass A { x: int, implements I { @ } }\nimplements I for A { @ }\n"
    ));
}

fn errors(text: &str) -> String {
    let mut out = String::new();
    for error in &parse(text).errors {
        let _ = writeln!(out, "{error:?}");
    }
    out
}

#[test]
fn list_spreads_are_elements_in_any_position() {
    let text = "function f() -> int[] {\n  [...a, 1, ...b, 2, ...c,]\n}\nfunction g() -> int[] {\n  [0 ...a ...b.c() 1]\n}\n";
    assert_eq!(errors(text), "");
    insta::assert_snapshot!(tree(text));
}

#[test]
fn map_spreads_are_members_in_any_position() {
    let text = "function f() -> map<string, int> {\n  own only = { ...a };\n  own kw = map { ...a, \"k\": 1 };\n  { ...a, \"k\": 1, ...b, \"j\": 2, ...c, }\n}\n";
    assert_eq!(errors(text), "");
    insta::assert_snapshot!(tree(text));
}

#[test]
fn spreads_nest_in_lists_and_maps() {
    let text = "function f() -> int {\n  own a = [...[...xs, 1], ...{ ...m }.keys()];\n  own b = { ...{ ...m, \"k\": [...xs] } };\n  1\n}\n";
    assert_eq!(errors(text), "");
    insta::assert_snapshot!(tree(text));
}

#[test]
fn a_spread_outside_a_literal_is_an_error() {
    insta::assert_snapshot!(errors(
        "function f(xs: int[], m: map<string, int>) -> int {\n  own a = (...xs);\n  own b = ...xs;\n  own c = if (true) { ...m } else { m };\n  own d = [..xs];\n  1\n}\n"
    ));
}

#[test]
fn a_spread_without_an_operand_is_reported() {
    insta::assert_snapshot!(tree(
        "function f() -> int {\n  own a = [...];\n  own b = [..., 1];\n  own c = { ... };\n  own d = { ..., \"k\": 1 };\n  1\n}\n"
    ));
}

#[test]
fn lookahead_disagreements_are_reported() {
    insta::assert_snapshot!(tree(
        "interface I requires <T> { x: int }\nfunction f() -> int {\n  own y = (f(x) as Foo).bar;\n  own z = ([1] as I).y;\n  1\n}\nclass C {\n  a: int\n  /// trailing doc at the end of the file"
    ));
}

#[test]
fn header_shapes_are_reported_in_place() {
    insta::assert_snapshot!(tree(
        "type M = `a${1}b`;\nfunction f() -> string {\n  for x in xs { x }\n  own t = ``;\n  t\n}\nfunction g() -> int { 1 }\n"
    ));
}

#[test]
fn nesting_is_bounded() {
    let n = 400;
    let text = format!(
        "function f() -> int {{\n  {}1{}\n}}\n",
        "(".repeat(n),
        ")".repeat(n)
    );
    let deep = parse(&text);
    assert!(
        deep.errors
            .iter()
            .any(|error| error.to_string().contains("nested more than")),
        "{:?}",
        deep.errors
    );
    let text = format!(
        "function f() -> int {{\n  own x = {}{};\n  1\n}}\n",
        "[".repeat(n),
        "]".repeat(n)
    );
    assert!(!parse(&text).errors.is_empty());
    for n in 120..=136 {
        let text = format!(
            "function f() -> int {{\n  {}{{ x }}{}\n}}\n",
            "g(".repeat(n),
            ")".repeat(n)
        );
        let parsed = parse(&text);
        assert!(n < 130 || !parsed.errors.is_empty(), "{n}");
    }
    let text = format!(
        "function f() -> int {{\n  {}1{}\n}}\n",
        "g((x) -> {{ own y = g(".repeat(40),
        "); y }})".repeat(40)
    );
    assert!(!parse(&text).errors.is_empty());
    let text = format!(
        "function f() -> string {{\n  {}1{}\n}}\n",
        "`${{".repeat(140),
        "}}`".repeat(140)
    );
    assert!(!parse(&text).errors.is_empty());
    for prefix in ["-", "!", "await "] {
        let text = format!(
            "function f() -> int {{\n  {}x\n}}\n",
            prefix.repeat(100_000)
        );
        assert!(!parse(&text).errors.is_empty(), "{prefix:?}");
    }
    let text = format!(
        "function f() -> int {{\n  x {}= 1;\n  1\n}}\n",
        "= x ".repeat(20_000)
    );
    let chain = parse(&text);
    assert_eq!(
        chain.errors.len(),
        1,
        "{:?}",
        &chain.errors[..chain.errors.len().min(3)]
    );
    let text = format!(
        "function f() -> int {{\n  {}1{}\n}}\n",
        "{".repeat(n),
        "}".repeat(n)
    );
    assert!(!parse(&text).errors.is_empty());
    let text = format!("type T = {}int{};\n", "(".repeat(n), ")".repeat(n));
    assert!(!parse(&text).errors.is_empty());
}

#[test]
fn recovery_decides_after_parsing() {
    insta::assert_snapshot!(tree(
        "type V = int | ( < ) -> string throws never\ntype A = (]) -> int\n@a({{ x }) function f() -> int { x }\n@foo(1) class A { }\ntype K = ( , T as I).Key\n"
    ));
}

#[test]
fn unclosed_bodies_resync_at_the_next_item() {
    insta::assert_snapshot!(tree(
        "function f() -> int {\n\nclass Foo { a: int }\nglobal X = 1;\n\ninterface R {\n\nenum E { A }\n"
    ));
}

#[test]
fn test_runner_object_literal_is_not_the_body() {
    insta::assert_snapshot!(tree(
        "test \"x\" with R { t: 0.5 } {\n  assert.is_true(true)\n}\n"
    ));
}

#[test]
fn trailing_minus_at_end_of_file() {
    insta::assert_snapshot!(tree("global x = 1\n-"));
}

#[test]
fn unclosed_block_comment_is_reported_once() {
    insta::assert_snapshot!(tree(
        "class A { a: int }\n/* never closed\nclass B { b: int }\n"
    ));
}

#[test]
fn templates_are_structural() {
    insta::assert_snapshot!(tree(
        "function f(xs: int[]) -> string {\n  own s = `n=${xs.len()} ${for (own x in xs)}${x},${endfor} ${if xs.len() > 1}many${else if xs.len() == 1}one${else}none${endif} ${if (true) { \"y\" } else { \"n\" }} ${ own w = 1; w }`\n  tag`x${s}`\n}\n"
    ));
}

#[test]
fn template_tags_out_of_place_are_reported() {
    insta::assert_snapshot!(tree(
        "function f() -> string {\n  `${endfor} ${for own x in xs}a${endif} ${if x}b${else}c${else}d${endif} ${if y}e`\n}\nfunction g() -> string { ``unclosed\n}\n"
    ));
}

#[test]
fn docs_and_directives_are_fields_of_their_declaration() {
    use baml_syntax::nodes::{AnyDoc, Directive, DirectiveKind, FunctionDef};
    let text = "// file header\n\n/// Adds.\n// a plain comment is transparent\n/// Twice.\n//rust:allow_object_writes\n/// baml:$trace=trace.span\nfunction f(x: int) -> int { x } // tail\n\n@dynamic\nclass C {\n  /// The field.\n  @alias(\"y\")\n  x: int\n}\n\n/// alias\ntype A = int;\n/// global\nglobal g = 1;\n";
    let parse = parse(text);
    assert!(parse.errors.is_empty(), "{:?}", parse.errors);
    let t = &parse.tree;
    let f = t.get(t.arenas().ids::<FunctionDef>().next().expect("f"));
    let kinds: Vec<Option<DirectiveKind>> = t
        .list(f.docs)
        .iter()
        .map(|doc| match doc {
            AnyDoc::Directive(id) => Some(t.get(*id).kind),
            AnyDoc::Doc(_) | AnyDoc::Attribute(_) | AnyDoc::Macro(_) | AnyDoc::Bogus(_) => None,
        })
        .collect();
    assert_eq!(
        kinds,
        [
            None,
            None,
            Some(DirectiveKind::RustObjectWrites),
            Some(DirectiveKind::Trace)
        ]
    );
    let trace = t.arenas().ids::<Directive>().last().expect("the hook");
    let hook = t.token_text(t.get(trace).token.idx);
    assert_eq!(
        DirectiveKind::trace_hook_value(hook).and_then(DirectiveKind::trace_hook_path),
        Some("trace.span")
    );
    insta::assert_snapshot!(tree(text));
}

#[test]
fn docs_that_document_nothing_are_errors() {
    insta::assert_snapshot!(tree(
        "function f() -> int {\n  /// not here\n  1\n}\nclass C {\n  x: int\n  /// orphan\n}\n//baml:nope\nfunction g() -> int { 1 }\n/// baml:$trace=bad()\nfunction h() -> int { 1 }\n"
    ));
}

#[test]
fn string_escapes_are_reported_where_the_literal_is() {
    insta::assert_snapshot!(tree(
        "function f(x: \"a\\d\") -> int {\n  own s = \"\\d\";\n  own b = b\"\\u{41}\u{e9}\";\n  own t = `a\\q${x}b\\z`;\n  own r = r\"\\d\";\n  match (x) { \"\\d\" => 1, _ => 2 }\n}\nclass C { @alias(\"\\d\") x: string }\n"
    ));
    let parse = parse("function f() -> string { \"\\d }");
    assert!(
        parse
            .errors
            .iter()
            .all(|error| !matches!(error, crate::ParseError::InvalidStringEscape { .. })),
        "{:?}",
        parse.errors
    );
}

#[test]
fn directives_belong_to_function_definitions() {
    insta::assert_snapshot!(tree(
        "/// baml:$trace=hook\nclass C {\n  //rust:allow_object_writes\n  x: int\n  /// baml:$trace=hook\n  function m(self) -> int { 1 }\n}\n//baml:trace_passthrough\nenum E {\n  //rust:async\n  A\n}\n/// baml:$trace=bad()\ntype T = int;\ninterface I {\n  //rust:allow_object_writes\n  function s(self) -> int;\n}\n//baml:nope\nglobal g = 1;\n/// baml:$trace=a\n/// baml:$trace=b\nfunction f() -> int { 1 }\n/// baml:$trace=bad()\nfunction g() -> int { 1 }\n/// baml:$trace=bad()\nfunction () -> int { 1 }\n"
    ));
}

#[test]
fn attributes_precede_the_declaration_they_annotate() {
    insta::assert_snapshot!(tree(
        "/// doc\n@a.b(1)\n/// more\n@c\nclass C { @d x: int, @e @f y: int }\n@g\nenum E {\n  @h\n  A\n  @i B\n}\n@j\ninterface I {\n  @k\n  x: int\n}\n"
    ));
}

#[test]
fn an_attribute_before_what_takes_none_is_an_error() {
    insta::assert_snapshot!(tree(
        "@b\ntype T = int\ninterface I {\n  @c\n  function m(self) -> int\n}\nclass C {\n  x: int\n  @orphan\n}\n@d\nglobal g = 1;\n@end\n"
    ));
}

#[test]
fn functions_and_methods_take_attributes() {
    let parse = parse(
        "@a\n/// doc\n@b(1)\nfunction f() -> int { 1 }\nclass C {\n  @c\n  function m(self) -> int { 1 }\n  implements I {\n    @d\n    function n(self) -> int { 1 }\n  }\n}\ninterface I {\n  @e\n  function o(self) -> int { 1 }\n}\nimplements I for int {\n  @f\n  function n(self) -> int { 1 }\n}\n",
    );
    assert!(parse.errors.is_empty(), "{:?}", parse.errors);
    assert_eq!(
        parse
            .tree
            .arenas()
            .ids::<baml_syntax::nodes::Attribute>()
            .count(),
        6
    );
}

#[test]
fn an_attribute_after_its_declaration_is_an_error() {
    insta::assert_snapshot!(tree(
        "class C {\n  x: int @a(\"x\") @b,\n  y: int @c\n  z: int\n}\nenum E {\n  A @d\n  B\n}\ntype T = int @e\ninterface I {\n  function f(self) -> int @g\n  y: int\n}\nglobal g = 1 @f\nclass D {}\n"
    ));
}

#[test]
fn four_slashes_are_a_plain_comment() {
    let parse = parse("////////\nfunction f() -> int {\n  //// banner\n  1\n}\n");
    assert!(parse.errors.is_empty(), "{:?}", parse.errors);
    assert_eq!(
        parse
            .tree
            .arenas()
            .ids::<baml_syntax::nodes::DocLine>()
            .count(),
        0
    );
}

#[test]
fn attributes_take_arguments() {
    let member = parse("class C { @check(a, \"s\", {{ j }}) x: int }\n");
    assert!(member.errors.is_empty(), "{:?}", member.errors);
    let attr = member
        .tree
        .arenas()
        .ids::<baml_syntax::nodes::Attribute>()
        .next()
        .expect("the attribute");
    let args = member.tree.get(attr).args.expect("arguments");
    assert_eq!(member.tree.list(member.tree.get(args).args).len(), 3);
}

#[test]
fn tree_index_links_parents_owners_and_covering_nodes() {
    use baml_syntax::{
        index::{TreeIndex, descendants},
        nodes::{BinaryExpr, FunctionDef, NodeKind},
        tree::AnyNodeId,
    };
    let text = "function f(x: int) -> int {\n  x + 1\n}\n";
    let parse = parse(text);
    assert!(parse.errors.is_empty(), "{:?}", parse.errors);
    let tree = &parse.tree;
    let index = TreeIndex::build(tree);
    assert!(index.is_for(tree));

    let root = tree.root_id();
    assert_eq!(index.parent(root), None);
    let f = AnyNodeId::of(tree.arenas().ids::<FunctionDef>().next().expect("f"));
    assert_eq!(index.parent(f), Some(root));
    let sum = AnyNodeId::of(tree.arenas().ids::<BinaryExpr>().next().expect("x + 1"));
    assert_eq!(index.ancestors(sum).last(), Some(root));
    assert!(index.ancestors(sum).any(|id| id == f));

    let plus = tree
        .tokens()
        .iter()
        .find(|&t| tree.token_text(t) == "+")
        .expect("+");
    assert_eq!(index.token_owner(plus), Some(sum));
    assert_eq!(index.token_owner(TokenIdx(plus.0 - 1)), None);

    let start = text.find("x + 1").expect("x + 1");
    let range = |s: usize, e: usize| {
        text_size::TextRange::new(
            text_size::TextSize::try_from(s).unwrap(),
            text_size::TextSize::try_from(e).unwrap(),
        )
    };
    assert_eq!(index.covering_node(tree, range(start, start + 5)), sum);
    assert_eq!(index.covering_node(tree, range(start + 1, start + 1)), sum);
    assert_eq!(index.covering_node(tree, range(0, text.len())), f);
    let gap = text.find(") ->").expect(") ->") + 1;
    assert_eq!(
        index.covering_node(tree, range(gap, gap)).kind(),
        NodeKind::FunctionDef
    );

    let all: Vec<AnyNodeId> = descendants(tree, root).collect();
    assert_eq!(all[0], root);
    assert_eq!(all.len(), tree.arenas().all_ids().len());
    assert!(descendants(tree, sum).count() >= 3);
}

#[test]
fn upcast_is_written_with_call_parentheses() {
    let accepted = parse(
        "function f(p: P, q: Q, y: int) -> int {\n  p.upcast<Named>().name;\n  self.upcast<I>().m();\n  g().upcast<Boxed<int>>();\n  q.upcast + q.upcast() + q.as + q.as();\n  h(q.upcast < y, y > p);\n  q.upcast < y\n}\n",
    );
    assert_eq!(accepted.errors, [], "the accepted spelling parses clean");
    let tree = accepted.tree.debug_tree();
    assert_eq!(tree.matches("UpcastExpr").count(), 3, "{tree}");
    assert_eq!(tree.matches("CallExpr").count(), 5, "{tree}");
}

#[test]
fn rejected_spellings_of_upcast_name_the_accepted_one() {
    use crate::ParseError;

    for (source, pointed_at, said) in [
        (
            "p.upcast<Named>.name",
            "upcast<Named>",
            "write `.upcast<Named>()` instead",
        ),
        (
            "p.upcast<Named>",
            "upcast<Named>",
            "write `.upcast<Named>()` instead",
        ),
        (
            "g().upcast<Boxed<int>> == p",
            "upcast<Boxed<int>>",
            "write `.upcast<Boxed<int>>()` instead",
        ),
        (
            "p.upcast<Named>\n  (1)",
            "upcast<Named>",
            "write `.upcast<Named>()` instead",
        ),
        (
            "p.upcast<Named>(1).name",
            "(1)",
            "`.upcast<Named>()` takes no arguments",
        ),
        (
            "p.upcast<Named>(strict = true)",
            "(strict = true)",
            "`.upcast<Named>()` takes no arguments",
        ),
    ] {
        let text = format!("function f() -> int {{\n  {source}\n}}\n");
        let rejected = parse(&text);
        let [ParseError::InvalidSyntax { message, range }] = rejected.errors.as_slice() else {
            panic!(
                "expected one syntax error for `{source}`, got {:#?}",
                rejected.errors
            );
        };
        assert_eq!(&text[*range], pointed_at, "`{source}`");
        assert!(message.contains(said), "`{source}`: {message}");
        assert_eq!(
            rejected.tree.debug_tree().matches("UpcastExpr").count(),
            1,
            "`{source}`"
        );
    }
}

/// `upcast` is a keyword only in `.upcast<T>()`, and a keyword spelled by a
/// constant only where the grammar gives it a meaning. Everywhere else a plain
/// word may stand each reads as that word does: the tree and the diagnostics of
/// each source below are those of the same source with an ordinary word in its
/// place.
#[test]
fn contextual_keywords_are_ordinary_words_elsewhere() {
    let sources = [
        "function f() -> string { env.upcast }",
        "function f() -> string? { env.upcast ?? env.OTHER }",
        "function f() -> int { own upcast = 1; upcast }",
        "function f() -> int { own upcast = 1; upcast }",
        "function f(xs: int[]) -> int { for (own upcast in xs) { upcast; } 0 }",
        "function f(v: (int, int)) -> int { match (v) { own (1, upcast) => upcast, _ => 0 } }",
        "function f(v: int?) -> int { if own upcast = v { upcast } else { 0 } }",
        "function f(v: C) -> int { match (v) { own C { upcast } => upcast, _ => 0 } }",
        "function f(v: C) -> int { match (v) { own C { upcast: n } => n, _ => 0 } }",
        "function f() -> int { g() catch (upcast) { _ => 1 } }",
        "function f() -> int { own g = (upcast) => upcast; g(1) }",
        "function f() -> int { own g = (upcast: int) -> int => upcast; g(1) }",
        "function f(upcast: int) -> int { upcast }",
        "function f() -> int { g(upcast = 1) }",
        "function f() -> int { g(1, upcast = 1, other = 2) }",
        "class C { upcast: int }",
        "class C { upcast: int, other: string }",
        "class C { other: int, upcast: string? = null }",
        "function f() -> C { C { upcast: 1 } }",
        "function f(upcast: int) -> C { C { upcast, other: 2 } }",
        "function f(c: C) -> int { c.upcast + c?.upcast + c.upcast() }",
        "function f(c: C) -> int { c.upcast = 1; c.upcast += 1; c.upcast }",
        "interface I { upcast: int }",
        "class C { real: int, implements I { upcast as real } }",
        "class C { upcast: int, implements I { real as upcast } }",
        "function upcast() -> int { 1 }",
        "function upcast<T>(x: T) -> T { x }",
        "function f() -> int { upcast() + upcast(1) + upcast<int>(1) }",
        "class C { function upcast(self) -> int { 1 } }",
        "class C { function upcast<T>(self, x: T) -> T { x } }",
        "interface I { function upcast(self) -> int throws never }",
        "function f() -> int { C.upcast() + C.upcast }",
        "class upcast { x: int }",
        "interface upcast { x: int }",
        "enum upcast { A, B }",
        "type upcast = int",
        "function f(x: upcast) -> upcast { x }",
        "function f(x: upcast<int>) -> upcast.Inner { x }",
        "function f<upcast>(x: upcast) -> upcast { x }",
        "function f() -> int { upcast.Inner.make() + root.upcast.value }",
        "function f() -> upcast.Inner { upcast.Inner { x: 1 } }",
        "function f(x: int) -> bool { x is upcast }",
        "implements upcast for C { }",
        "implements I for upcast { }",
        "enum E { upcast, Other }",
        "enum E { Other upcast }",
        "function f() -> E { E.upcast }",
        "function f(e: E) -> int { match (e) { E.upcast => 1, _ => 0 } }",
        "function f() -> map<string, int> { { upcast: 1 } }",
        "function f() -> map<string, int> { map { upcast: 1, other: 2 } }",
        "function f(upcast: int) -> int[] { [upcast, upcast] }",
        "function f(upcast: string) -> string { `a ${upcast} b` }",
        "test upcast { }",
        "test \"t\" { own upcast = 1; assert.equal(upcast, 1) }",
        "function upcast(x: string) -> string { x }",
        "@upcast class C { @alias(upcast) x: int }",
        "//baml:upcast\nfunction f() -> int { 1 }",
    ];
    let mut differences = String::new();
    for &kind in [TokenKind::Upcast].iter().chain(TokenKind::WORDS) {
        let keyword = kind.describe();
        // The same length as the keyword, so every range is comparable.
        let plain = format!("{}0", &keyword[..keyword.len() - 1]);
        let read = |source: &str, word: &str| {
            let parse = parse(&source.replace("upcast", word));
            format!("{}{:#?}", parse.tree.debug_tree(), parse.errors)
                .replace(&format!("{kind:?} \"{keyword}\""), "Word \"_\"")
                .replace(keyword, "_")
                .replace(&plain, "_")
        };
        for source in sources {
            if read(source, keyword) != read(source, &plain) {
                let _ = writeln!(differences, "`{keyword}`: {source}");
            }
        }
    }
    assert!(
        differences.is_empty(),
        "these do not read as a plain word:\n{differences}"
    );
}

#[test]
fn rust_crate_syntax_parses_cleanly() {
    use baml_syntax::nodes::{ClassDef, FunctionDef};

    let source = r#"
rust function bare() -> int

//rust:async
rust "http" function get(url: string) -> string

rust class Bare {}

rust "http" class Response {
    rust function status(self) -> int
    rust "other" function helper() -> int
    rust "http" function headers(self) -> string
}

class Plain {
    rust: string,
    rust "http" function fetch(self) -> string
}
"#;
    let parsed = parse(source);
    assert_eq!(parsed.errors, [], "expected zero parse errors");

    let tree = &parsed.tree;
    let classes: Vec<_> = tree
        .arenas()
        .ids::<ClassDef>()
        .map(|id| {
            let c = tree.get(id);
            let name = tree.token_text(tree.get(c.name.unwrap()).token.idx);
            let rust_crate = c
                .rust_crate
                .map(|lit| tree.token_text(tree.get(lit).token.idx));
            (name, c.rust.is_some(), rust_crate)
        })
        .collect();
    assert_eq!(
        classes,
        vec![
            ("Bare", true, None),
            ("Response", true, Some("\"http\"")),
            ("Plain", false, None),
        ]
    );

    let funcs: Vec<_> = tree
        .arenas()
        .ids::<FunctionDef>()
        .map(|id| {
            let f = tree.get(id);
            let name = tree.token_text(tree.get(f.name.unwrap()).token.idx);
            let rust_crate = f
                .rust_crate
                .map(|lit| tree.token_text(tree.get(lit).token.idx));
            (name, f.modifier.is_some(), rust_crate)
        })
        .collect();
    assert_eq!(
        funcs,
        vec![
            ("bare", true, None),
            ("get", true, Some("\"http\"")),
            ("status", true, None),
            ("helper", true, Some("\"other\"")),
            ("headers", true, Some("\"http\"")),
            ("fetch", true, Some("\"http\"")),
        ]
    );

    let bad_builtin = parse("builtin \"http\" function nope() -> int\n");
    assert!(
        !bad_builtin.errors.is_empty(),
        "expected parse error for `builtin \"http\" function`"
    );
}

#[test]
fn typed_wildcard_match_patterns_parse_cleanly() {
    use baml_syntax::nodes::WildcardPattern;

    let source = r#"
class Box {
    value: int | string,
}

function f(v: int | string, xs: (int | string)[], b: Box, pair: (int | string, string)) -> int {
    own _: int = 1;
    own _: int | string = v;
    own a = match (v) {
        own _: int => 1,
        own _: string => 2,
    };
    own b1 = match (v) {
        own _: int | string => 3,
    };
    own b2 = match (v) {
        (own _: int) | (own _: string) => 4,
    };
    own c = match (xs) {
        [own _: int, ..] => 5,
        own _ => 6,
    };
    own d = match (b) {
        Box { value: own _: string } => 7,
        _ => 8,
    };
    own e = match (pair) {
        (own _: int, own _: string) => 9,
        _ => 10,
    };
    a + b1 + b2 + c + d + e
}
"#;
    let parsed = parse(source);
    assert_eq!(parsed.errors, [], "expected zero parse errors");

    let ascribed_count = parsed
        .tree
        .arenas()
        .ids::<WildcardPattern>()
        .filter(|&id| parsed.tree.get(id).ascription.is_some())
        .count();
    assert_eq!(ascribed_count, 11, "expected 11 ascribed wildcard patterns");

    let missing_ty = parse("function g(v: int) -> int { match (v) { own _: => 1 } }\n");
    assert!(
        !missing_ty.errors.is_empty(),
        "expected parse error for incomplete `own _:`"
    );

    let bare_ascribed = parse("function g(v: int) -> int { match (v) { _: int => 1 } }\n");
    assert!(
        !bare_ascribed.errors.is_empty(),
        "expected parse error for bare `_: int` without `own`"
    );
}

#[test]
fn throws_and_implements_are_names_where_they_open_nothing() {
    for text in [
        // The shapes `ast.Function` and `ast.Class` are declared with.
        "class Function {\n  returns: Type\n  throws: Type?\n  body: Block\n}",
        "class Class {\n  methods: Function[]\n  implements: Implements[]\n  tags: Tag[]\n}",
        "class C { throws: int, implements: int }",
        "interface I {\n  throws: int\n  implements: int\n}",
        "enum E { throws implements }",
        "enum E { implements A }",
        "function f(implements: int, x: int, y: int) -> bool { implements < x > y }",
        "function f(throws: int, implements: int) -> int { throws + implements }",
        "function f(c: C) -> int { c.throws + c.implements }",
        "function f(c: C?) -> int? { c?.throws }",
        "function f() -> C { C { throws: 1, implements: 2 } }",
        "function f(throws: int, implements: int) -> C { C { throws, implements } }",
        "function f(c: C) -> int { own C { throws, implements } = c; throws }",
        "function f() -> int { own throws = 1; own implements = 2\n implements\n}",
        "function f() -> int { g(throws = 1, implements = 2) }",
        "type T = (throws: int, implements: int) -> int throws E",
        "implements I for C {\n  throws as implements\n  implements as throws\n}",
    ] {
        assert_eq!(errors(text), "", "{text}");
    }
}

#[test]
fn throws_and_implements_still_open_their_clauses() {
    for (text, node) in [
        ("function f() -> int throws E { 1 }", "ThrowsClause"),
        (
            "function f() -> int throws a.E | throw_.F { 1 }",
            "ThrowsClause",
        ),
        ("type T = () -> int throws E", "ThrowsClause"),
        ("global f = () -> int throws E { 1 }", "ThrowsClause"),
        ("global f = () -> throws E { 1 }", "ThrowsClause"),
        ("class C {\n  implements I { }\n}", "ImplementsBlock"),
        ("class C {\n  implements a.I<int> { }\n}", "ImplementsBlock"),
        (
            "class C {\n  x: int\n  implements I { }\n}",
            "ImplementsBlock",
        ),
        ("implements I for C { }", "ImplementsFor"),
        ("implements<T> I<T> for C<T> { }", "ImplementsFor"),
        ("default implements I for C { }", "ImplementsFor"),
    ] {
        let tree = tree(text);
        assert!(
            tree.contains(node) && !tree.contains("---"),
            "{text}\n{tree}"
        );
    }
    // Without its braces it is no field.
    assert!(errors("class C {\n  implements I\n}").contains("'{'"));
    // The clause can follow its return type on the next line, and a field
    // named `throws` can follow a function-typed one.
    assert!(tree("function f() -> int\n  throws E { 1 }").contains("ThrowsClause"));
    let fields = tree("class C {\n  f: () -> int\n  throws: int\n}");
    assert!(
        !fields.contains("ThrowsClause") && !fields.contains("---"),
        "{fields}"
    );
}

/// An `implements` head still marks where an unclosed body ends.
#[test]
fn an_implements_head_ends_an_unclosed_body() {
    for text in [
        "function f() -> int {\n  1\n\nimplements I for C { }\n",
        "enum E {\n  A\n\nimplements I for C { }\n",
        "function f() -> C {\n  C { x: 1\n\nimplements I for C { }\n",
    ] {
        let tree = tree(text);
        assert!(tree.contains("ImplementsFor"), "{text}\n{tree}");
    }
}

#[test]
fn dollar_names_are_errors() {
    let texts = [
        "function f() -> int { own $x = 1; 2 }",
        "function f($x: int) -> int { 1 }",
        "function f() -> int { $x }",
        "function f() -> int { g($x = 1) }",
        "function f(c: C) -> int { c.$x }",
        "function $x() -> int { 1 }",
        "class $x { }",
        "class C { $x: int }",
        "enum E { $x }",
        "type T = $x",
        "global $x = 1",
        "function f(a: a.$x) -> int { 1 }",
        "@$x\nclass C { }",
    ];
    for name in ["$x", "x$y", "x$y$z"] {
        for text in texts {
            let text = text.replace("$x", name);
            let errors = errors(&text);
            let expected = format!("`{name}` is not a valid name: a name cannot contain `$`");
            assert_eq!(errors.matches(&expected).count(), 1, "{text}\n{errors}");
        }
    }
    assert_eq!(errors("function f() -> int { g(1, $trace = t()) }"), "");
    assert!(errors("function f() -> int { own $trace = 1; 2 }").contains("not a valid name"));
    let parameter = errors("function f($trace: int) -> int { 1 }");
    assert!(
        parameter.contains("reserved for invocation tracing")
            && !parameter.contains("not a valid name"),
        "{parameter}"
    );
}

#[test]
fn macro_functions_and_attributes() {
    let text = "macro function logged(f: ast.Function) -> ast.Item[] { [f] }\n\
                #[logged]\nfunction a() -> int { 1 }\n\
                /// Docs.\n#[tools.deprecated(\"use b\", level = 2)]\n@Alias(\"x\")\nclass C {\n  x: int\n  #[logged]\n  function m(self) -> int { 1 }\n}\n\
                #[m] enum E { A }\n#[m] type T = int\n#[m] interface I { }\n#[m] implements I for C { }\n#[m] global x = 1\n#[m] test \"t\" { 1 }\n";
    assert_eq!(errors(text), "");
    assert_eq!(tree(text).matches("MacroAttribute").count(), 9);
    // `macro` and `quote` are names everywhere else.
    assert_eq!(
        errors("function macro(quote: int) -> int { own macro = quote; f(quote = macro) }"),
        ""
    );
    assert!(errors("#[logged]\n").contains("must directly precede the declaration it changes"));
    assert!(errors("#[]\nfunction a() -> int { 1 }").contains("macro name"));
    assert!(errors("#[m\nfunction a() -> int { 1 }").contains("']'"));
    let unfinished = errors("#[m x]\nfunction a() -> int { 1 }");
    assert_eq!(unfinished.lines().count(), 1, "{unfinished}");
    assert!(unfinished.contains("']'"), "{unfinished}");
}

/// The declaration after a missing `}` keeps its `#[...]`.
#[test]
fn a_macro_attribute_ends_an_unclosed_body() {
    for body in [
        "function f() -> int { 1",
        "function f() -> int { own x = 1;",
        "function f() -> int { own x = A { a: 1,",
        "function f() -> int { own x = { \"a\": 1",
        "function f() -> int { match (x) { 1 => 2,",
        "class A { a: int",
        "enum E { A",
        "interface I { a: int",
        "implements I for D { ",
    ] {
        let text = format!("{body}\n#[m]\nclass C {{ x: int }}\n");
        assert!(tree(&text).contains("MacroAttribute"), "{text}");
        for error in errors(&text).lines() {
            assert!(error.contains("'}'"), "{text}\n{error}");
        }
    }
    // A stray `#` is no macro.
    let stray = errors("function f() -> int { own x = 1; # one\n x }");
    assert!(stray.contains("\"expression\""), "{stray}");
}

#[test]
fn quoted_code_has_splices() {
    let text =
        "function f() -> int { own c = quote { own $x = g($y, $z.w); $body }; h(quote { }, c) }";
    assert_eq!(errors(text), "");
    assert_eq!(tree(text).matches("QuoteExpr").count(), 2);
    assert_eq!(errors("function f() -> int { quote { a } }"), "");
    // Braces with fields construct an object, and a body stays a body.
    for object in ["{ a: 1 }", "{ a, b }", "{ a, }", "{ ...q }"] {
        let text = format!("function f() -> int {{ quote {object} }}");
        assert_eq!(errors(&text), "");
        assert!(!tree(&text).contains("QuoteExpr"), "{text}");
    }
    assert!(!tree("function f() -> int { if quote { 1 } else { 2 } }").contains("QuoteExpr"));
    assert!(!tree("function f() -> int { own y = quote\n { 1 } }").contains("QuoteExpr"));
    // A splice ends with the quote.
    assert!(errors("function f() -> int { g(quote { $x }, $y) }").contains("`$y` is not a valid"));
    assert!(errors("function f() -> int { quote { quote { 1 } } }").contains("inside another"));
}

#[test]
fn a_scope_is_a_block_and_scope_is_a_name() {
    let text = "function f() -> int { own a = scope { own x = 1; x }; scope { }; g(scope { a }) }";
    assert_eq!(errors(text), "");
    assert_eq!(tree(text).matches("ScopeExpr").count(), 3);
    let caught = "function f() -> int { scope { spawn { 1 }; 2 } catch (e) { _ => 3 } }";
    assert_eq!(errors(caught), "");
    assert!(tree(caught).contains("ScopeExpr"));
    for source in [
        "function f(scope: int) -> int { own y = scope + scope; scope }",
        "function f() -> int { own scope = 1; scope }",
        "function f(c: C) -> int { c.scope + c.scope() + scope(1) + scope[0] }",
        "function scope() -> int { 1 }",
        "class C { scope: int }",
        "function f() -> C { C { scope: 1 } }",
        // Braces with fields construct an object, and a body stays a body.
        "function f() -> int { scope { a: 1 } }",
        "function f() -> int { scope { a, b } }",
        "function f() -> int { scope { ...q } }",
        "function f() -> int { if scope { 1 } else { 2 } }",
        "function f() -> int { while scope { 1 } 2 }",
        "function f() -> int { own y = scope\n { 1 } }",
        "function f() -> scope { (scope\n {}) }",
        "function f() -> scope { (scope /*\n*/ {}) }",
    ] {
        assert_eq!(errors(source), "", "{source}");
        assert!(!tree(source).contains("ScopeExpr"), "{source}");
    }
}

#[test]
fn own_is_a_binding_before_a_name_and_a_name_elsewhere() {
    for source in [
        "function f() -> int { own x = 1; own // c\n y: int = 2; x + y }",
        "function f(p: (int, int)) -> int { own (a, b) = p; own (c, (d, _)) = (1, p); a }",
        "function f(xs: int[]) -> int { own as = 1; own [a, ..r] = xs else { return 0 }; own []: int[] = xs; a }",
        "function f(c: C) -> int { own C { a, b: (x, y) } = c; own n.C<int> { a } = c; a }",
        "function f(xs: int[]) -> int { for (own x in xs) { } for (own (a, b) in xs) { } 1 }",
        "function f(c: C) -> int { if own x: int = c { x } else { while own [a] = c { } 1 } }",
        "function f(c: C) -> int { match (c) { own C { a } | D { a } => a, own (a, 1) => a, own x => 1 } }",
        "function f(c: C) -> int { match (c) { (own a, [own b, ..own r]) => a, C { a: own x } => x } }",
        // `own` covers every alternative, and starts anew after a colon.
        "function f(c: C) -> int { match (c) { own (a, 1) | (1, a) => a, own x: (own y, _) => y } }",
    ] {
        assert_eq!(errors(source), "", "{source}");
        assert!(tree(source).contains("introducer: Own"), "{source}");
    }
    let every_alternative = "function f(c: C) -> int { match (c) { own (a, _) | (_, a) => a, own C { b: x } | D { b: x } => x } }";
    assert_eq!(errors(every_alternative), "");
    assert!(!tree(every_alternative).contains("TypePattern"));
    for source in [
        "function f(own: int) -> int { own + own * own }",
        "function f(own: C) -> int { own.x + own.m() + own?.y }",
        "function f(own: C) -> int { own(1); own(1, 2) == own[0] }",
        "function f(own: int) -> int { own = 2; own += 1; own }",
        "function f(own: int) -> int { if (own == 1) { own } else { -own } }",
        "function f(own: int) -> bool { own is int }",
        "function f(own: A) -> B { own as B }",
        "function own() -> own { own }",
        "class own { own: own }",
        "function f(c: own) -> C { C { own: 1 } }",
        "function f(c: C) -> int { match (c) { own => 1, own[] => 2, own.X => 3 } }",
        "function f(c: C) -> bool { c is own }",
        "function f(own: int) -> int { own catch_all_panics (e) { _ => 1 } }",
    ] {
        assert_eq!(errors(source), "", "{source}");
        assert!(!tree(source).contains("introducer: Own"), "{source}");
    }
}

#[test]
fn a_binding_word_in_the_wrong_place_is_one_error() {
    for (source, message) in [
        (
            "function f() -> int { let x = 1; x }",
            "write `own` instead of `let`",
        ),
        (
            "function f() -> int { let (a, b) = (1, 2); a }",
            "write `own` instead of `let`",
        ),
        (
            "function f(c: C) -> int { match (c) { let x: int => x, _ => 1 } }",
            "write `own` instead of `let`",
        ),
        (
            "function f() -> int { global x = 1; x }",
            "only allowed outside a function",
        ),
        ("own x = 1;", "starts with `global`"),
        ("let x = 1;", "starts with `global`"),
        (
            "function f(p: P) -> int { own (own a, b) = p; a }",
            "already covers this name",
        ),
        (
            "function f(p: P) -> int { own C { a: own x } = p; x }",
            "already covers this name",
        ),
        (
            "function f(p: P) -> int { match (p) { own C { a } | own D { a } => a } }",
            "already covers this name",
        ),
        (
            "function f(p: P) -> int { match (p) { C { a } => a, _ => 1 } }",
            "write `own` or `borrow` in front of the class",
        ),
        (
            "function f() -> int { own a = own b = 1; a }",
            "expected: \"expression\"",
        ),
    ] {
        let found = errors(source);
        assert_eq!(found.lines().count(), 1, "{source}\n{found}");
        assert!(found.contains(message), "{source}\n{found}");
    }
}

#[test]
fn global_is_a_declaration_before_a_name_and_a_name_elsewhere() {
    assert_eq!(errors("global x = 1;\nglobal y: int = x\nclass C { }"), "");
    for source in [
        "function f(global: int) -> int { global + global.x + global(1) }",
        "function global() -> int { global = 2; global }",
        "class global { global: global }",
        "global global = 1;",
    ] {
        assert_eq!(errors(source), "", "{source}");
    }
}

#[test]
fn type_binds_a_type_in_a_body() {
    let bound =
        "function f(t: T) -> int { type A = t; type B extends I & J = t else { return 1 }; 1 }";
    assert_eq!(errors(bound), "");
    assert_eq!(tree(bound).matches("TypeBindingStmt").count(), 2);
    for source in [
        "function f(type: int) -> int { type = 2; type + type.x }",
        "function f(type: C) -> int { type(1); type\n x }",
    ] {
        assert_eq!(errors(source), "", "{source}");
        assert!(!tree(source).contains("TypeBindingStmt"), "{source}");
    }
}

/// A field or a declared parameter needs its `:`; a lambda's parameter may
/// leave out its type altogether.
#[test]
fn a_type_needs_its_colon() {
    for text in [
        "class C { x int }",
        "interface I { x int }",
        "class C { x }",
        "function f(x int) -> int { 1 }",
        "function f(x) -> int { 1 }",
    ] {
        assert!(errors(text).contains("expected: \"':'\""), "{text}");
    }
    assert_eq!(errors("global f = (x) -> { x };"), "");
}

#[test]
fn a_parameter_says_how_it_holds_its_value() {
    for (source, word) in [
        ("function f(mut x: int, own y: C) -> int { 1 }", "word: Mut"),
        ("class C { function f(mut self) -> int { 1 } }", "word: Mut"),
        ("class C { function f(own self) -> int { 1 } }", "word: Own"),
        (
            "class C { function f(last self) -> int { 1 } }",
            "word: Last",
        ),
        (
            "interface I { function f(mut self, own x: C) -> int }",
            "word: Mut",
        ),
        (
            "function f() -> int { g((mut x, own y: C) -> { 1 }) }",
            "word: Mut",
        ),
        ("type T = (mut item: Item, own Item) -> void", "word: Own"),
        ("type T = (mut ((int) -> void)) -> void", "word: Mut"),
        ("type T = (own (int) -> void) -> void", "word: Own"),
        ("type T = mut (int) -> void", "word: Mut"),
        ("type T = (int | once () -> void)[]", "word: Once"),
        (
            "class C { a: int, mut b: int\n mut own: int }",
            "mutable: Mut",
        ),
        ("interface I { mut a: int }", "mutable: Mut"),
    ] {
        assert_eq!(errors(source), "", "{source}");
        assert!(tree(source).contains(word), "{source}\n{}", tree(source));
    }
    // Each word is a name before anything but a name.
    for source in [
        "function f(mut: int, own: int, last: int) -> int { mut + own + last }",
        "function f() -> int { g((mut, own) -> { 1 }) }",
        "type T = (mut: int, own?: int) -> void",
        "type T = (mut, own | int, once[], mut?) -> mut",
        "class C { mut: int, own: int, last: once, lends: int }",
        "interface I { mut: int, lends: int }",
        "function f() -> lends { lends }",
        "function f(once: (int) -> int) -> int { once(1) }",
    ] {
        assert_eq!(errors(source), "", "{source}");
        let tree = tree(source);
        assert!(!tree.contains("word:"), "{source}\n{tree}");
        assert!(!tree.contains("mutable:"), "{source}\n{tree}");
    }
}

#[test]
fn a_function_lends_what_it_lists() {
    for source in [
        "function f(a: C) -> C lends { a } { a }",
        "function f(mut a: C) -> C lends mut { mut a.b.c, a.d, } { a.b.c }",
        "function f() -> C lends {} throws E { c }",
        "class C { function f(mut self) -> int lends mut { mut self.x } { self.x } }",
        "interface I { function f(self) -> int lends { self }\n a: int }",
        "type T = (a: C) -> C lends { a } throws E",
        "type T = ((a: C) -> C lends mut { a })[]",
        "function f() -> int { g((c) -> C lends { c } { c }) }",
        "function f() -> int { g((c) -> lends { c } { c }) }",
    ] {
        assert_eq!(errors(source), "", "{source}");
        assert!(tree(source).contains("LendsClause"), "{source}");
    }
    for (source, message) in [
        (
            "function f(a: C) -> C throws E lends { a } { a }",
            "write `lends` before `throws`",
        ),
        (
            "type T = (a: C) -> C throws E lends { a }",
            "write `lends` before `throws`",
        ),
        (
            "function f(a: C) -> C lends { own a } { a }",
            "takes no `own`",
        ),
        (
            "function f(last a: C) -> C { a }",
            "`last` is only for `self`",
        ),
        ("type T = (mut int)", "needs `->`"),
        ("type T = (int, own C)", "needs `->`"),
    ] {
        let errors = errors(source);
        assert!(errors.contains(message), "{source}\n{errors}");
        assert_eq!(errors.lines().count(), 1, "{source}\n{errors}");
    }
}

#[test]
fn a_closure_lists_what_it_changes_and_takes() {
    for source in [
        "function f() -> int { g(() -> |mut x, own y.z| { x = 1 }) }",
        "function f() -> int { g(() -> int |mut x| { 1 }) }",
        "function f() -> int { g(() -> A | B |own x,| { 1 }) }",
        "function f() -> int { g(() -> int throws A | B |own x| { 1 }) }",
        "function f() -> int { g(() -> C lends { } |own x| { x }) }",
        "function f() -> int { own t = spawn |own x| { x }; 1 }",
        "function f() -> int { own t = spawn \"name\" with g() |own x| { x }; 1 }",
    ] {
        assert_eq!(errors(source), "", "{source}");
        assert!(tree(source).contains("CaptureList"), "{source}");
    }
    let unmarked = errors("function f() -> int { g(() -> |x| { x }) }");
    assert!(unmarked.contains("write `mut` or `own`"), "{unmarked}");
    assert_eq!(unmarked.lines().count(), 1, "{unmarked}");
    // `|` between types or values is what it was.
    for source in [
        "function f() -> int { g(() -> A | mut { 1 }) }",
        "type T = A | mut | own",
        "type T = () -> int | mut () -> int",
        "function f(a: int, mut: int) -> int { a | mut }",
    ] {
        assert!(!tree(source).contains("CaptureList"), "{source}");
    }
}

#[test]
fn borrow_is_a_binding_before_a_name_and_a_name_elsewhere() {
    for (source, changed) in [
        (
            "function f(c: C) -> int { borrow a = c.x; borrow mut b: int = c.y; a }",
            1,
        ),
        (
            "function f(c: C) -> int { borrow [mut a, .., mut b] = c.xs else { return 0 }; a }",
            2,
        ),
        (
            "function f(c: C) -> int { borrow n.C<int> { a, mut b, c: mut d } = c; a }",
            2,
        ),
        (
            "function f(c: C) -> int { borrow (a, (mut b, _: int)) = c; borrow mut mut = c; a }",
            2,
        ),
        (
            "function f(xs: C[]) -> int { for (borrow x in xs) { } for (borrow mut x in xs) { } 1 }",
            1,
        ),
        (
            "function f(c: C) -> int { if (borrow [mut a] = c.xs) { a } else { while borrow x: D = c { } 1 } }",
            1,
        ),
        (
            "function f(c: C) -> int { match (c) { borrow mut d: D => 1, borrow C { a: mut x } | D { a: mut x } => x, borrow _: E => 1 } }",
            3,
        ),
    ] {
        assert_eq!(errors(source), "", "{source}");
        let tree = tree(source);
        assert!(tree.contains("introducer: Borrow"), "{source}");
        assert_eq!(
            tree.matches("mutable: Mut").count(),
            changed,
            "{source}\n{tree}"
        );
    }
    for source in [
        "function f(borrow: int) -> int { borrow + borrow * borrow.x + borrow(1) }",
        "function f(borrow: int) -> int { borrow = 2; borrow[0] == borrow }",
        "function f(borrow: A) -> B { borrow as B }",
        "function borrow() -> borrow { borrow }",
        "class borrow { borrow: borrow, drop: int, lend: int, binding_lifetime: int }",
        "function f(c: C) -> int { match (c) { borrow => 1, borrow[] => 2, mut => 3, mut[] => 4 } }",
    ] {
        assert_eq!(errors(source), "", "{source}");
        assert!(!tree(source).contains("introducer: Borrow"), "{source}");
    }
}

#[test]
fn a_misplaced_mut_in_a_pattern_is_one_error() {
    for (source, message) in [
        (
            "function f(c: C) -> int { own mut x = c; 1 }",
            "an owner can always change its value; write only `own`",
        ),
        (
            "function f(c: C) -> int { own [mut x] = c; 1 }",
            "an owner can always change its value",
        ),
        (
            "function f(c: C) -> int { borrow mut [x] = c; 1 }",
            "in front of each name",
        ),
        (
            "function f(c: C) -> int { borrow mut D { x } = c; 1 }",
            "in front of each name",
        ),
        (
            "function f(c: C) -> int { borrow D { mut x: y } = c; 1 }",
            "write `mut` after the colon",
        ),
        (
            "function f(c: C) -> int { match (c) { mut x: int => 1, _ => 2 } }",
            "write `borrow mut`",
        ),
        (
            "function f(c: C) -> int { borrow (own a, b) = c; 1 }",
            "the `borrow` in front of the whole pattern already covers this name",
        ),
        ("borrow x = 1;", "starts with `global`"),
    ] {
        let found = errors(source);
        assert_eq!(found.lines().count(), 1, "{source}\n{found}");
        assert!(found.contains(message), "{source}\n{found}");
    }
}

#[test]
fn a_value_says_that_it_is_taken_or_changed() {
    for (source, count) in [
        (
            "function f(a: C) -> int { g(mut a, own a.b[0], x = own a, a) }",
            3,
        ),
        (
            "function f(a: C) -> C { C { x: own a, y: mut a.b, z: a } }",
            2,
        ),
        ("function f(a: C) -> C[] { [own a, mut a.b, a, ...a] }", 2),
        (
            "function f(a: C) -> map<string, C> { { \"a\": own a, \"b\": mut a.b } }",
            2,
        ),
        ("function f(a: C) -> int { a.m(own a)?.(mut a) }", 2),
    ] {
        assert_eq!(errors(source), "", "{source}");
        let tree = tree(source);
        assert_eq!(tree.matches("HeldExpr").count(), count, "{source}\n{tree}");
    }
    for source in [
        "function f(own: int, mut: int) -> int { g(own, mut, own + mut, own(1), mut.x, own = 1) }",
        "function f(own: int, mut: int) -> int[] { [own, mut[0], own.x] }",
        "function f(own: int, mut: int) -> C { C { own, mut: mut } }",
    ] {
        assert_eq!(errors(source), "", "{source}");
        assert!(!tree(source).contains("HeldExpr"), "{source}");
    }
    // Nowhere else.
    for source in [
        "function f(a: C) -> C { return mut a }",
        "function f(a: C) -> int { (own a).m() }",
        "function f(a: C) -> int { 1 + mut a }",
        "function f(a: C) -> int { match (a) { D => own a, _ => 1 } }",
    ] {
        let errors = errors(source);
        assert!(
            errors.contains("in front of an argument"),
            "{source}\n{errors}"
        );
        assert_eq!(errors.lines().count(), 1, "{source}\n{errors}");
    }
}

#[test]
fn drop_lend_and_binding_lifetime_take_an_operand_on_their_line() {
    for (source, node) in [
        ("function f(x: C) -> int { drop x; 1 }", "DropStmt"),
        ("function f(x: C) -> int { drop x\n 1 }", "DropStmt"),
        ("function f(x: C) -> int { lend x.y[0] }", "LendExpr"),
        ("function f(x: C) -> int { lend x.y; }", "LendExpr"),
        ("function f(x: C) -> int { lend [x, x] }", "LendExpr"),
        ("function f(x: C) -> int { lend (x, x) }", "LendExpr"),
        (
            "function f(x: C) -> int { match (x) { D => lend x.y, _ => lend g(x) } }",
            "LendExpr",
        ),
        (
            "function f(x: C) -> int { (binding_lifetime x).level }",
            "BindingLifetimeExpr",
        ),
        (
            "function f(x: C) -> int { g(binding_lifetime x.y, 1) }",
            "BindingLifetimeExpr",
        ),
    ] {
        assert_eq!(errors(source), "", "{source}");
        assert!(tree(source).contains(node), "{source}\n{}", tree(source));
    }
    for source in [
        "function f(drop: int) -> int { drop + drop.x; drop = 2; drop(1); drop }",
        "function f(x: C) -> int { x.drop(); drop\n x }",
        "function f(lend: int) -> int { lend(1) + lend[0] - lend; lend\n x }",
        "function f(binding_lifetime: int) -> int { binding_lifetime(1) + binding_lifetime.x }",
        "function f(lend: A) -> B { lend as B }",
    ] {
        assert_eq!(errors(source), "", "{source}");
        let tree = tree(source);
        for node in ["DropStmt", "LendExpr", "BindingLifetimeExpr"] {
            assert!(!tree.contains(node), "{source}\n{tree}");
        }
    }
    let part = errors("function f(x: C) -> int { drop x.y; 1 }");
    assert!(part.contains("`drop` ends one name"), "{part}");
    assert_eq!(part.lines().count(), 1, "{part}");
}
