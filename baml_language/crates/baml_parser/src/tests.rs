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
        "function f(x: int) -> int {\n  let a = --x;\n  let b = ++x;\n  a\n}\n"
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
        "function f() -> int {\n  for (let i = 0 i < 3; i += 1) {}\n  for (let i = 0; i < 3 i += 1) {}\n  for (;;) {}\n  0\n}\n"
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
        "function f() -> Foo {\n  let s = Foo { \"a\": 1, b: 2, `c`: 3 };\n  s\n}\n"
    ));
}

#[test]
fn zero_progress_shapes_terminate() {
    insta::assert_snapshot!(tree(
        "function f() -> int {\n  let m = map { < };\n  let o = Foo { catch_all_panics a: 1 };\n  x catch (e) { - => 1 }\n}\nclass A { x: int, implements I { @ } }\nimplements I for A { @ }\n"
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
    let text = "function f() -> map<string, int> {\n  let only = { ...a };\n  let kw = map { ...a, \"k\": 1 };\n  { ...a, \"k\": 1, ...b, \"j\": 2, ...c, }\n}\n";
    assert_eq!(errors(text), "");
    insta::assert_snapshot!(tree(text));
}

#[test]
fn spreads_nest_in_lists_and_maps() {
    let text = "function f() -> int {\n  let a = [...[...xs, 1], ...{ ...m }.keys()];\n  let b = { ...{ ...m, \"k\": [...xs] } };\n  1\n}\n";
    assert_eq!(errors(text), "");
    insta::assert_snapshot!(tree(text));
}

#[test]
fn a_spread_outside_a_literal_is_an_error() {
    insta::assert_snapshot!(errors(
        "function f(xs: int[], m: map<string, int>) -> int {\n  let a = (...xs);\n  let b = ...xs;\n  let c = if (true) { ...m } else { m };\n  let d = [..xs];\n  1\n}\n"
    ));
}

#[test]
fn a_spread_without_an_operand_is_reported() {
    insta::assert_snapshot!(tree(
        "function f() -> int {\n  let a = [...];\n  let b = [..., 1];\n  let c = { ... };\n  let d = { ..., \"k\": 1 };\n  1\n}\n"
    ));
}

#[test]
fn lookahead_disagreements_are_reported() {
    insta::assert_snapshot!(tree(
        "interface I requires <T> { x: int }\nfunction f() -> int {\n  let y = (f(x) as Foo).bar;\n  let z = ([1] as I).y;\n  1\n}\nclass C {\n  a: int\n  /// trailing doc at the end of the file"
    ));
}

#[test]
fn header_shapes_are_reported_in_place() {
    insta::assert_snapshot!(tree(
        "type M = `a${1}b`;\nfunction f() -> string {\n  for x in xs { x }\n  let t = ``;\n  t\n}\nfunction g() -> int { 1 }\n"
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
        "function f() -> int {{\n  let x = {}{};\n  1\n}}\n",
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
        "g((x) -> {{ let y = g(".repeat(40),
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
        "function f() -> int {\n\nclass Foo { a: int }\nconst X = 1;\n\ninterface R {\n\nenum E { A }\n"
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
    insta::assert_snapshot!(tree("let x = 1\n-"));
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
        "function f(xs: int[]) -> string {\n  let s = `n=${xs.len()} ${for (let x in xs)}${x},${endfor} ${if xs.len() > 1}many${else if xs.len() == 1}one${else}none${endif} ${if (true) { \"y\" } else { \"n\" }} ${ let w = 1; w }`\n  tag`x${s}`\n}\n"
    ));
}

#[test]
fn template_tags_out_of_place_are_reported() {
    insta::assert_snapshot!(tree(
        "function f() -> string {\n  `${endfor} ${for let x in xs}a${endif} ${if x}b${else}c${else}d${endif} ${if y}e`\n}\nfunction g() -> string { ``unclosed\n}\n"
    ));
}

#[test]
fn docs_and_directives_are_fields_of_their_declaration() {
    use baml_syntax::nodes::{AnyDoc, Directive, DirectiveKind, FunctionDef};
    let text = "// file header\n\n/// Adds.\n// a plain comment is transparent\n/// Twice.\n//rust:allow_object_writes\n/// baml:$trace=trace.span\nfunction f(x: int) -> int { x } // tail\n\n@dynamic\nclass C {\n  /// The field.\n  @alias(\"y\")\n  x: int\n}\n\n/// alias\ntype A = int;\n/// global\nlet g = 1;\n";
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
        "function f(x: \"a\\d\") -> int {\n  let s = \"\\d\";\n  let b = b\"\\u{41}\u{e9}\";\n  let t = `a\\q${x}b\\z`;\n  let r = r\"\\d\";\n  match (x) { \"\\d\" => 1, _ => 2 }\n}\nclass C { @alias(\"\\d\") x: string }\n"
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
        "/// baml:$trace=hook\nclass C {\n  //rust:allow_object_writes\n  x: int\n  /// baml:$trace=hook\n  function m(self) -> int { 1 }\n}\n//baml:trace_passthrough\nenum E {\n  //rust:async\n  A\n}\n/// baml:$trace=bad()\ntype T = int;\ninterface I {\n  //rust:allow_object_writes\n  function s(self) -> int;\n}\n//baml:nope\nlet g = 1;\n/// baml:$trace=a\n/// baml:$trace=b\nfunction f() -> int { 1 }\n/// baml:$trace=bad()\nfunction g() -> int { 1 }\n/// baml:$trace=bad()\nfunction () -> int { 1 }\n"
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
        "@b\ntype T = int\ninterface I {\n  @c\n  function m(self) -> int\n}\nclass C {\n  x: int\n  @orphan\n}\n@d\nlet g = 1;\n@end\n"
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
        "class C {\n  x: int @a(\"x\") @b,\n  y: int @c\n  z: int\n}\nenum E {\n  A @d\n  B\n}\ntype T = int @e\ninterface I {\n  function f(self) -> int @g\n  y: int\n}\nlet g = 1 @f\nclass D {}\n"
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
        "function f() -> int { let upcast = 1; upcast }",
        "function f() -> int { const upcast = 1; upcast }",
        "function f(xs: int[]) -> int { for (let upcast in xs) { upcast; } 0 }",
        "function f(v: (int, int)) -> int { match (v) { (1, let upcast) => upcast, _ => 0 } }",
        "function f(v: int?) -> int { if let upcast = v { upcast } else { 0 } }",
        "function f(v: C) -> int { match (v) { C { upcast } => upcast, _ => 0 } }",
        "function f(v: C) -> int { match (v) { C { upcast: let n } => n, _ => 0 } }",
        "function f() -> int { g() catch (upcast) { _ => 1 } }",
        "function f() -> int { let g = (upcast) => upcast; g(1) }",
        "function f() -> int { let g = (upcast: int) -> int => upcast; g(1) }",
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
        "test \"t\" { let upcast = 1; assert.equal(upcast, 1) }",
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
    let _: int = 1;
    let _: int | string = v;
    let a = match (v) {
        let _: int => 1,
        let _: string => 2,
    };
    let b1 = match (v) {
        let _: int | string => 3,
    };
    let b2 = match (v) {
        (let _: int) | (let _: string) => 4,
    };
    let c = match (xs) {
        [let _: int, ..] => 5,
        let _ => 6,
    };
    let d = match (b) {
        Box { value: let _: string } => 7,
        _ => 8,
    };
    let e = match (pair) {
        (let _: int, let _: string) => 9,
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

    let missing_ty = parse("function g(v: int) -> int { match (v) { let _: => 1 } }\n");
    assert!(
        !missing_ty.errors.is_empty(),
        "expected parse error for incomplete `let _:`"
    );

    let bare_ascribed = parse("function g(v: int) -> int { match (v) { _: int => 1 } }\n");
    assert!(
        !bare_ascribed.errors.is_empty(),
        "expected parse error for bare `_: int` without `let`"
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
        "function f(c: C) -> int { let C { throws, implements } = c; throws }",
        "function f() -> int { let throws = 1; let implements = 2\n implements\n}",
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
        ("const f = () -> int throws E { 1 }", "ThrowsClause"),
        ("const f = () -> throws E { 1 }", "ThrowsClause"),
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
        "function f() -> int { let $x = 1; 2 }",
        "function f($x: int) -> int { 1 }",
        "function f() -> int { $x }",
        "function f() -> int { g($x = 1) }",
        "function f(c: C) -> int { c.$x }",
        "function $x() -> int { 1 }",
        "class $x { }",
        "class C { $x: int }",
        "enum E { $x }",
        "type T = $x",
        "const $x = 1",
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
    assert!(errors("function f() -> int { let $trace = 1; 2 }").contains("not a valid name"));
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
                #[m] enum E { A }\n#[m] type T = int\n#[m] interface I { }\n#[m] implements I for C { }\n#[m] const x = 1\n#[m] test \"t\" { 1 }\n";
    assert_eq!(errors(text), "");
    assert_eq!(tree(text).matches("MacroAttribute").count(), 9);
    // `macro` and `quote` are names everywhere else.
    assert_eq!(
        errors("function macro(quote: int) -> int { let macro = quote; f(quote = macro) }"),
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
        "function f() -> int { let x = 1;",
        "function f() -> int { let x = A { a: 1,",
        "function f() -> int { let x = { \"a\": 1",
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
    let stray = errors("function f() -> int { let x = 1; # one\n x }");
    assert!(stray.contains("\"expression\""), "{stray}");
}

#[test]
fn quoted_code_has_splices() {
    let text =
        "function f() -> int { let c = quote { let $x = g($y, $z.w); $body }; h(quote { }, c) }";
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
    assert!(!tree("function f() -> int { let y = quote\n { 1 } }").contains("QuoteExpr"));
    // A splice ends with the quote.
    assert!(errors("function f() -> int { g(quote { $x }, $y) }").contains("`$y` is not a valid"));
    assert!(errors("function f() -> int { quote { quote { 1 } } }").contains("inside another"));
}

#[test]
fn a_scope_is_a_block_and_scope_is_a_name() {
    let text = "function f() -> int { let a = scope { let x = 1; x }; scope { }; g(scope { a }) }";
    assert_eq!(errors(text), "");
    assert_eq!(tree(text).matches("ScopeExpr").count(), 3);
    let caught = "function f() -> int { scope { spawn { 1 }; 2 } catch (e) { _ => 3 } }";
    assert_eq!(errors(caught), "");
    assert!(tree(caught).contains("ScopeExpr"));
    for source in [
        "function f(scope: int) -> int { let y = scope + scope; scope }",
        "function f() -> int { let scope = 1; scope }",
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
        "function f() -> int { let y = scope\n { 1 } }",
    ] {
        assert_eq!(errors(source), "", "{source}");
        assert!(!tree(source).contains("ScopeExpr"), "{source}");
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
    assert_eq!(errors("const f = (x) -> { x };"), "");
}

#[test]
fn ownership_syntax_cst_structure() {
    use baml_syntax::{
        complete::CompleteTree,
        nodes::{
            AnyArrayElement, AnyExpr, AnyForStep, AnyItem, AnyPattern, AnyStmt, AnyType,
            BindingLifetimeExpr, CaptureList, ClassDef, DropStmt, FunctionDef, FunctionType,
            GlobalDef, GlobalSpawnExpr, IfExpr, IfLetExpr, LambdaExpr, LendStmt, LendsClause,
            LetStmt, SpawnExpr,
        },
    };

    // 1. Re-attaching `lends` to FunctionDef rather than return FunctionType.
    let renamer = "function renamer(mut cart: Cart) -> mut (string) -> void lends mut { mut cart } {\n  borrow mut f = (name: string) -> |mut cart| { cart.rename(0, name); };\n  lend f\n}\n";
    let parsed = parse(renamer);
    assert_eq!(parsed.errors, [], "{renamer}");
    assert!(CompleteTree::try_from(&parsed.tree).is_ok());
    let fns: Vec<_> = parsed.tree.arenas().ids::<FunctionDef>().collect();
    assert_eq!(fns.len(), 1);
    let f = parsed.tree.get(fns[0]);
    assert!(f.lends.is_some(), "lends must attach to FunctionDef");
    let ret = parsed.tree.get(f.ret.unwrap());
    let Ok(AnyType::Function(fn_ty_id)) = ret.ty else {
        panic!("expected FunctionType return");
    };
    let fn_ty = parsed.tree.get(fn_ty_id);
    assert!(fn_ty.modifier.is_some(), "expected `mut` on FunctionType");
    assert!(
        fn_ty.lends.is_none(),
        "lends must NOT attach to return FunctionType"
    );
    assert_eq!(parsed.tree.arenas().ids::<LendStmt>().count(), 1);
    assert_eq!(parsed.tree.arenas().ids::<CaptureList>().count(), 1);

    // 2. Function types with modifiers, param modifiers, lends, and throws.
    let fn_types = "\
type F1 = mut (int) -> void;
type F2 = once () -> void;
type F3 = (mut r: Cart, int) -> Item lends mut { mut r.items };
type F4 = (mut Cart, own Item) -> void throws Err;
type F5 = (mut (int) -> void)[];
type F6 = (mut (int) -> void) -> void;
type F7 = (mut f: mut (int) -> void) -> void;
type F8 = (mut: int, own?: string) -> void;
function f() -> ((mut r: Cart, int) -> Item lends mut { mut r.items }) { g }
";
    let parsed = parse(fn_types);
    assert_eq!(parsed.errors, [], "{fn_types}");
    assert!(CompleteTree::try_from(&parsed.tree).is_ok());
    let fn_ty_with_lends = parsed
        .tree
        .arenas()
        .ids::<FunctionType>()
        .filter(|&id| parsed.tree.get(id).lends.is_some())
        .count();
    assert_eq!(fn_ty_with_lends, 2);

    // 3. Globals, mut fields, param modifiers, lends clauses, drop/lend, captures, spawns, binding_lifetime.
    let comprehensive = r#"
global MAX_ITEMS = 7;
global CURRENCIES: string[] = ["USD", "EUR"];
global sold = Mutex.new(0);

class Item {
  mut name: string
  customer: string
  mut: int

  implements baml.Drop {
    function drop(last self) -> void throws never {
      print(self.name);
    }
  }
}

interface Store {
  mut count: int
  function item(mut self, index: int) -> Item lends mut { mut self.items } throws Err;
}

function demo(own item: Item, mut cart: Cart, own: int, mut: int, last: int) -> void {
  own prices = [1, 2, 3];
  borrow items = cart.items;
  borrow mut first = cart.items[0];
  borrow mut = 1;
  drop first;
  drop items;

  own Cart { items } = cart;
  borrow Zip { first, second, mut curr } = z;
  borrow Zip { mut, own } = z;

  if (borrow [mut a, .., mut b] = cart.items) {
    a.name = "Lamp";
    b.name = "Mug";
  } else if (borrow c: Circle = shape) {
    print(c);
  }

  while borrow x = iter.next() {
    print(x);
  }
  while borrow mut x = iter.next() {
    print(x);
  }

  for (borrow x in cart.items) { print(x); }
  for (borrow mut x in cart.items) { x.name = "A"; }
  for (own x in new_items) { cart.items.push(own x); }
  for (borrow (a, b) in z) { print(a, b); }
  for (borrow node = list; node != null; borrow node = node.next) { print(node); }
  for (borrow mut node = list; node != null; borrow mut node = node.next) { print(node); }

  match (new_items) {
    own [head, ..rest] => { print(head, rest); },
    borrow (p, q) => { print(p, q); },
    borrow mut c: Circle => { c.points.push(1); },
    own g: OnceFunction => { g(); },
    _ => {}
  }

  own f1 = () -> |own prices, mut total| { total += prices.length(); };
  own f2 = (x: int) -> int |mut total| { total += x; total };
  own f3 = (x: int) -> int | string |mut total| { total += x; total };
  own f4 = (x: int) -> int throws E |mut total| { total += x; total };

  scope {
    own j1 = spawn |mut prices| { prices.push(1); };
    own j2 = spawn |mut warehouse.mugs| { warehouse.mugs.push(2); };
    print(await j1, await j2);
  }
  global_spawn |own prices, own tx| { tx.send(own prices); };
  global_spawn { print(MAX_ITEMS); };
  global_spawn "bg" with ctx { print(MAX_ITEMS); };

  print(binding_lifetime cart);
  print((binding_lifetime cart.items).level);

  own c = Cart.new(own Item { name: "Mug" });
  add_freebie(mut prices);
  labeled(x = own item, y = mut prices);
  borrow lists = [own prices, mut sale, ...rest];
  borrow mut writer = Writer { list: mut prices, at: 0 };
  borrow shorthand = Holder { own x, mut y };
  borrow m = { "a": own prices, "b": mut sale };
}
"#;
    let parsed = parse(comprehensive);
    assert_eq!(parsed.errors, [], "{comprehensive}");
    assert!(CompleteTree::try_from(&parsed.tree).is_ok());
    assert_eq!(parsed.tree.arenas().ids::<GlobalDef>().count(), 3);
    assert_eq!(parsed.tree.arenas().ids::<ClassDef>().count(), 1);
    assert_eq!(parsed.tree.arenas().ids::<DropStmt>().count(), 2);
    assert_eq!(parsed.tree.arenas().ids::<IfLetExpr>().count(), 2);
    assert_eq!(parsed.tree.arenas().ids::<LambdaExpr>().count(), 4);
    assert_eq!(parsed.tree.arenas().ids::<SpawnExpr>().count(), 2);
    assert_eq!(parsed.tree.arenas().ids::<GlobalSpawnExpr>().count(), 3);
    assert_eq!(parsed.tree.arenas().ids::<BindingLifetimeExpr>().count(), 2);
    assert_eq!(parsed.tree.arenas().ids::<LendsClause>().count(), 1);
    assert!(
        parsed.tree.arenas().ids::<LetStmt>().any(|id| parsed
            .tree
            .get(id)
            .introducer
            .mut_kw
            .is_some())
    );
    assert!(
        parsed
            .tree
            .arenas()
            .ids::<baml_syntax::nodes::CForHeader>()
            .all(|id| matches!(parsed.tree.get(id).step, Some(AnyForStep::Let(_))))
    );
    assert!(
        parsed
            .tree
            .arenas()
            .ids::<baml_syntax::nodes::ArrayLiteral>()
            .any(|id| parsed
                .tree
                .list(parsed.tree.get(id).elements)
                .iter()
                .any(|e| matches!(e.value, AnyArrayElement::Pass(_))))
    );
    assert!(
        parsed
            .tree
            .arenas()
            .ids::<baml_syntax::nodes::ArrayPattern>()
            .any(|id| parsed.tree.get(id).introducer.is_some())
    );
    assert!(
        parsed
            .tree
            .arenas()
            .ids::<baml_syntax::nodes::TuplePattern>()
            .any(|id| parsed.tree.get(id).introducer.is_some())
    );
    assert!(
        parsed
            .tree
            .arenas()
            .ids::<baml_syntax::nodes::FieldPattern>()
            .any(|id| parsed.tree.get(id).mut_kw.is_some())
    );

    // 4. Contextual disambiguations: ownership keywords remain valid expressions/identifiers.
    let disambig = r#"
function f(own: int, borrow: int[], mut: int, drop: int, lend: int[], global_spawn: int, binding_lifetime: int) -> int {
  own = 1;
  borrow(own);
  borrow[0] = 2;
  own.foo;
  borrow + 1;
  drop(own);
  x.drop();
  drop = 1;
  drop + 1;
  drop.foo;
  lend(own);
  lend[0];
  lend = 1;
  lend + 1;
  lend.foo;
  global_spawn = 1;
  global_spawn(own);
  global_spawn.foo;
  binding_lifetime = 1;
  binding_lifetime(own);
  binding_lifetime.foo;
  if (borrow(own)) { 1 }
  g(own, mut, own = 1, mut = 2, own(1), mut[0], own + 1, mut.foo);
  let xs = [own, mut];
  let obj1 = Foo { own: 1, mut: 2 };
  let obj2 = Foo { own, mut };
  drop
  own
}
"#;
    let parsed = parse(disambig);
    assert_eq!(parsed.errors, [], "{disambig}");
    assert!(CompleteTree::try_from(&parsed.tree).is_ok());
    assert_eq!(parsed.tree.arenas().ids::<DropStmt>().count(), 0);
    assert_eq!(parsed.tree.arenas().ids::<LendStmt>().count(), 0);
    assert_eq!(parsed.tree.arenas().ids::<GlobalSpawnExpr>().count(), 0);
    assert_eq!(parsed.tree.arenas().ids::<BindingLifetimeExpr>().count(), 0);
    assert_eq!(parsed.tree.arenas().ids::<IfLetExpr>().count(), 0);
    assert_eq!(parsed.tree.arenas().ids::<IfExpr>().count(), 1);
    // Verify no LetStmt used own/borrow/mut as introducer here.
    for id in parsed.tree.arenas().ids::<LetStmt>() {
        assert_eq!(
            parsed
                .tree
                .tokens()
                .kind(parsed.tree.get(id).introducer.kw.idx),
            TokenKind::Let
        );
    }
    let _ = (
        AnyItem::Global,
        AnyStmt::Drop,
        AnyExpr::BindingLifetime,
        AnyPattern::Array,
    );
}

/// Every fenced `baml` code block in `docs/ownership/ownership.md` parses with zero errors.
#[test]
fn all_ownership_doc_snippets_parse_cleanly() {
    use baml_syntax::complete::CompleteTree;

    let doc_path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/ownership/ownership.md");
    let content = std::fs::read_to_string(&doc_path)
        .unwrap_or_else(|e| panic!("reading {}: {e}", doc_path.display()));

    let mut snippets = Vec::new();
    let mut rest = content.as_str();
    while let Some(start) = rest.find("```baml\n") {
        let after = &rest[start + "```baml\n".len()..];
        let end = after
            .find("\n```")
            .unwrap_or_else(|| panic!("unclosed ```baml block"));
        snippets.push(&after[..end]);
        rest = &after[end + "\n```".len()..];
    }
    assert!(
        snippets.len() >= 160,
        "expected ~161 snippets in ownership.md, found {}",
        snippets.len()
    );

    let mut failures = Vec::new();
    for (i, snippet) in snippets.iter().enumerate() {
        // Split top-level declarations (`class`, `function`, `global`, `enum`, `interface`, `type`)
        // from top-level example statements (wrapped in a helper function).
        let (items, stmts) = split_doc_snippet(snippet);
        let source = if stmts.trim().is_empty() {
            items
        } else {
            format!("{items}\nfunction _doc_snippet_{i}() -> void {{\n{stmts}\n}}\n")
        };
        let parsed = parse(&source);
        if !parsed.errors.is_empty() || CompleteTree::try_from(&parsed.tree).is_err() {
            failures.push(format!(
                "snippet #{i}:\n{snippet}\nwrapped:\n{source}\nerrors: {:?}\n",
                parsed.errors
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} ownership.md snippets failed to parse:\n{}",
        failures.len(),
        snippets.len(),
        failures.join("\n---\n")
    );
}

fn split_doc_snippet(snippet: &str) -> (String, String) {
    let mut items = String::new();
    let mut stmts = String::new();
    let mut in_item = false;
    let mut saw_open = false;
    let mut brace_depth: i32 = 0;

    for line in snippet.lines() {
        let trimmed = line.trim();
        if !in_item
            && brace_depth == 0
            && (trimmed.starts_with("class ")
                || trimmed.starts_with("function ")
                || trimmed.starts_with("global ")
                || trimmed.starts_with("enum ")
                || trimmed.starts_with("interface ")
                || trimmed.starts_with("type ")
                || trimmed.starts_with("implements "))
        {
            in_item = true;
            saw_open = false;
        }
        let code_part = line.split("//").next().unwrap_or(line);
        let opens = i32::try_from(code_part.bytes().filter(|&b| b == b'{').count()).unwrap();
        let closes = i32::try_from(code_part.bytes().filter(|&b| b == b'}').count()).unwrap();
        if opens > 0 {
            saw_open = true;
        }
        brace_depth += opens - closes;

        if in_item {
            items.push_str(line);
            items.push('\n');
            if brace_depth <= 0
                && (saw_open || trimmed.starts_with("global ") || trimmed.starts_with("type "))
            {
                in_item = false;
                saw_open = false;
                brace_depth = 0;
            }
        } else {
            stmts.push_str(line);
            stmts.push('\n');
        }
    }
    (items, stmts)
}

#[test]
fn match_scrutinee_ownership_modes_and_contextual_own_parse() {
    use baml_syntax::{
        nodes::{AnyMatchScrutinee, MatchExpr},
        token::TokenKind,
    };

    let source = r#"
function f(x: int, a: int, b: int, own: int) -> void {
    match (x) { _ => {} }
    match (borrow x) { _ => {} }
    match (borrow mut x) { _ => {} }
    match (own x) { _ => {} }
    match (own) { _ => {} }
    match (own.x) { _ => {} }
    match (own()) { _ => {} }
    match (own (a, b)) { _ => {} }
}
"#;
    let parsed = parse(source);
    assert_eq!(parsed.errors, [], "expected zero parse errors");

    let matches: Vec<_> = parsed
        .tree
        .arenas()
        .ids::<MatchExpr>()
        .map(|id| {
            let m = parsed.tree.get(id);
            match m.scrutinee.expect("scrutinee") {
                AnyMatchScrutinee::Paren(paren_id) => {
                    let paren = parsed.tree.get(paren_id);
                    paren.introducer.map(|intro| {
                        (
                            parsed.tree.tokens().kind(intro.kw.idx),
                            intro.mut_kw.is_some(),
                        )
                    })
                }
                other => panic!("expected Paren scrutinee, got {other:?}"),
            }
        })
        .collect();

    assert_eq!(
        matches,
        vec![
            None,                             // match (x)
            Some((TokenKind::Borrow, false)), // match (borrow x)
            Some((TokenKind::Borrow, true)),  // match (borrow mut x)
            Some((TokenKind::Own, false)),    // match (own x)
            None,                             // match (own)
            None,                             // match (own.x)
            None,                             // match (own())
            Some((TokenKind::Own, false)),    // match (own (a, b))
        ]
    );
}
