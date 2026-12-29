//! Declaration-layer tests: the tree shape and diagnostics for small inputs.
//! Bodies and expressions are `Bogus` until their layers land.

use std::fmt::Write as _;

use baml_syntax::token::TokenIdx;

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

/// Print the tree and diagnostics of one file: `BAML_PARSE_DUMP=<path>`.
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
fn removed_items_and_recovery() {
    insta::assert_snapshot!(tree(
        "retry_policy R { max_retries 3 }\ngenerator g { output_type python }\ntemplate_string Tpl(x: string) #\"hi\"#\ntype_builder { class X { a int } }\ndynamic class D { a int }\ntest Legacy { functions [F] args { a 1 } }\nclasss Oops { a int }\ntyppe Two = int\n"
    ));
}

/// A removed AI-function body without its `}` ends before the next item, a
/// test included; "test" at the start of a prompt's line is only text.
#[test]
fn an_unclosed_removed_body_ends_before_the_next_test() {
    const BODY: &str = "function F() -> string {\n  client: \"openai/gpt-4o\"\n  prompt: `hello\ntest \"text\" {`\n";
    for next in [
        "test \"next\" {}\n",
        "testset \"next\" {}\n",
        "test Legacy { functions [F] }\n",
        "class Next {}\n",
    ] {
        let parse = parse(&format!("{BODY}{next}"));
        let items = parse
            .tree
            .list(parse.tree.get(parse.tree.root()).items)
            .len();
        assert_eq!(items, 2, "{next}: {:?}", parse.errors);
    }
}

/// A test inside a removed body's prompt interpolation is part of that body.
#[test]
fn a_test_inside_a_removed_prompt_does_not_end_the_body() {
    let parse = parse(
        "function F() -> string {\n  client: \"openai/gpt-4o\"\n  prompt: `${{\n    test \"inner\" {}\n    \"hello\"\n  }}`\n}\n",
    );
    let items = parse
        .tree
        .list(parse.tree.get(parse.tree.root()).items)
        .len();
    assert_eq!((items, parse.errors.len()), (1, 1), "{:?}", parse.errors);
}

/// A `type_builder` block in a removed body gets its own report, and the
/// `class` heads inside it do not end the body.
#[test]
fn a_type_builder_in_a_removed_body_is_reported_and_skipped() {
    for colon in ["", ":"] {
        let parse = parse(&format!(
            "function F() -> string {{\n  client: \"openai/gpt-4o\"\n  prompt: `hello`\n  type_builder{colon} {{\n    class Inner {{\n      a int\n    }}\n    dynamic class D {{\n      b int\n    }}\n  }}\n}}\nclass Next {{}}\n"
        ));
        let items = parse
            .tree
            .list(parse.tree.get(parse.tree.root()).items)
            .len();
        assert_eq!((items, parse.errors.len()), (2, 2), "{:?}", parse.errors);
        assert!(
            parse
                .errors
                .iter()
                .all(|error| matches!(error, crate::ParseError::RemovedFeature { .. })),
            "{:?}",
            parse.errors
        );
    }
}

#[test]
fn missing_pieces_are_reported_once() {
    insta::assert_snapshot!(tree(
        "function (x) -> {\nclass {\nenum E { A int | string }\n"
    ));
}

/// `//#` is lexed as an ordinary line comment trivia and accepted everywhere.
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

/// A prefix operator binds above every binary operator: `-a * b` is
/// `(-a) * b`; its operand still takes the postfix forms (`-a.b()`).
#[test]
fn prefix_operators_bind_above_binary_operators() {
    insta::assert_snapshot!(tree(
        "function f(a: int, b: int) -> int { -a * b + -a.b() }"
    ));
}

/// BAML has no `++`/`--`: `--x` is two negations and `++x` is an error at
/// its first `+`.
#[test]
fn there_are_no_increment_operators() {
    insta::assert_snapshot!(tree(
        "function f(x: int) -> int {\n  let a = --x;\n  let b = ++x;\n  a\n}\n"
    ));
}

/// A `-` opening a line continues the expression before it unless it is
/// glued to its operand: blanks, trailing blanks, a comment or a line break
/// after it all subtract; `-1` on a line of its own negates.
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

/// Both `;` of a C-style `for` header are required.
#[test]
fn a_c_style_for_header_demands_both_semicolons() {
    insta::assert_snapshot!(tree(
        "function f() -> int {\n  for (let i = 0 i < 3; i += 1) {}\n  for (let i = 0; i < 3 i += 1) {}\n  for (;;) {}\n  0\n}\n"
    ));
}

/// A `<` inside a parenthesised argument is a comparison: the generic
/// look-ahead skips bracket groups whole and stops at an unmatched closer.
#[test]
fn a_comparison_inside_a_parenthesised_argument_is_not_a_generic() {
    insta::assert_snapshot!(tree(
        "function f(a: int, b: int, c: int, d: int) -> bool {\n  g((a < b), (c > (d)))\n}\n"
    ));
    insta::assert_snapshot!(tree(
        "function f() -> int {\n  h<(a: int) -> int>(x) + k<int[]>()\n}\n"
    ));
}

/// A quoted key in a constructed object is reported where it stands; the
/// constructor is not left behind as a bare path.
#[test]
fn a_quoted_object_key_is_an_error_at_the_key() {
    insta::assert_snapshot!(tree(
        "function f() -> Foo {\n  let s = Foo { \"a\": 1, b: 2, `c`: 3 };\n  s\n}\n"
    ));
}

/// Shapes whose recovery once consumed nothing and looped forever: a map or
/// object member at a token that starts no expression, `@@` in an
/// `implements` body, a catch arm whose pattern fails before its `=>`.
#[test]
fn zero_progress_shapes_terminate() {
    insta::assert_snapshot!(tree(
        "function f() -> int {\n  let m = map { < };\n  let o = Foo { catch_all_panics a: 1 };\n  x catch (e) { - => 1 }\n}\nclass A { x: int, implements I { @@dynamic } }\nimplements I for A { @@ }\n"
    ));
}

/// The errors of `text`, one per line, with no tree.
fn errors(text: &str) -> String {
    let mut out = String::new();
    for error in &parse(text).errors {
        let _ = writeln!(out, "{error:?}");
    }
    out
}

/// A `...operand` is an element of a list literal in any position: first,
/// middle, last, repeated, before a trailing comma, with no commas at all.
#[test]
fn list_spreads_are_elements_in_any_position() {
    let text = "function f() -> int[] {\n  [...a, 1, ...b, 2, ...c,]\n}\nfunction g() -> int[] {\n  [0 ...a ...b.c() 1]\n}\n";
    assert_eq!(errors(text), "");
    insta::assert_snapshot!(tree(text));
}

/// A `...operand` is a member of a map literal in any position, with or
/// without the `map` keyword. A `{` followed by `...` is a map, never a
/// block: no statement begins with `...`.
#[test]
fn map_spreads_are_members_in_any_position() {
    let text = "function f() -> map<string, int> {\n  let only = { ...a };\n  let kw = map { ...a, \"k\": 1 };\n  { ...a, \"k\": 1, ...b, \"j\": 2, ...c, }\n}\n";
    assert_eq!(errors(text), "");
    insta::assert_snapshot!(tree(text));
}

/// Spreads nest: the operand is any expression, a literal with its own
/// spreads included.
#[test]
fn spreads_nest_in_lists_and_maps() {
    let text = "function f() -> int {\n  let a = [...[...xs, 1], ...{ ...m }.keys()];\n  let b = { ...{ ...m, \"k\": [...xs] } };\n  1\n}\n";
    assert_eq!(errors(text), "");
    insta::assert_snapshot!(tree(text));
}

/// `...` begins no expression: it is an element of a list or map literal (or
/// a member of a constructed object) and nothing else. A braced body is a
/// block, so a spread inside one is an error rather than a map; `..` stays
/// the rest of a pattern.
#[test]
fn a_spread_outside_a_literal_is_an_error() {
    insta::assert_snapshot!(errors(
        "function f(xs: int[], m: map<string, int>) -> int {\n  let a = (...xs);\n  let b = ...xs;\n  let c = if (true) { ...m } else { m };\n  let d = [..xs];\n  1\n}\n"
    ));
}

/// A spread with no operand is reported once and never loops.
#[test]
fn a_spread_without_an_operand_is_reported() {
    insta::assert_snapshot!(tree(
        "function f() -> int {\n  let a = [...];\n  let b = [..., 1];\n  let c = { ... };\n  let d = { ..., \"k\": 1 };\n  1\n}\n"
    ));
}

/// Lookaheads that accepted more than the grammar: a disagreement is a
/// diagnostic, never a panic.
#[test]
fn lookahead_disagreements_are_reported() {
    insta::assert_snapshot!(tree(
        "interface I requires <T> { x: int }\nfunction f() -> int {\n  let y = (f(x) as Foo).bar;\n  let z = ([1] as I).y;\n  1\n}\nclass C {\n  a: int\n  /// trailing doc at the end of the file"
    ));
}

/// `for x in xs` names its missing `let`; a backtick string is not a type;
/// an unclosed multi-tick template is reported at its opener.
#[test]
fn header_shapes_are_reported_in_place() {
    insta::assert_snapshot!(tree(
        "type M = `a${1}b`;\nfunction f() -> string {\n  for x in xs { x }\n  let t = ``;\n  t\n}\nfunction g() -> int { 1 }\n"
    ));
}

/// Nesting is bounded: past the limit the construct is reported and skipped
/// instead of exhausting the stack.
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
    // A block entered at the limit: its first statement is reported and
    // skipped, whatever exact level the block itself landed on (no panic at
    // any depth around the limit; past it, an error).
    for n in 120..=136 {
        let text = format!(
            "function f() -> int {{\n  {}{{ x }}{}\n}}\n",
            "g(".repeat(n),
            ")".repeat(n)
        );
        let parsed = parse(&text);
        assert!(n < 130 || !parsed.errors.is_empty(), "{n}");
    }
    // Lambdas nest about four levels each; template interpolations one.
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
    // A prefix operator or an `await` nests one level per operator.
    for prefix in ["-", "!", "await "] {
        let text = format!(
            "function f() -> int {{\n  {}x\n}}\n",
            prefix.repeat(100_000)
        );
        assert!(!parse(&text).errors.is_empty(), "{prefix:?}");
    }
    // A flat assignment chain is not nesting: one error, no stack per link.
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

/// Malformed inputs that once panicked or swallowed the items after them.
#[test]
fn recovery_decides_after_parsing() {
    insta::assert_snapshot!(tree(
        "type V = int | ( < ) -> string throws never\ntype A = (]) -> int\n@a({{ x }) function f() -> int { x }\n@foo(1) class A { }\ntype K = ( , T as I).Key\n"
    ));
}

#[test]
fn unclosed_bodies_resync_at_the_next_item() {
    insta::assert_snapshot!(tree(
        "function f() -> int {\n\nclass Foo { a int }\nconst X = 1;\n\nretry_policy R {\n\nenum E { A }\n"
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
        "class A { a int }\n/* never closed\nclass B { b int }\n"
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
    // In a body, before a removed `@@` attribute, and an unknown directive.
    insta::assert_snapshot!(tree(
        "function f() -> int {\n  /// not here\n  1\n}\nclass C {\n  /// orphan\n  @@dynamic\n  x: int\n}\n//baml:nope\nfunction g() -> int { 1 }\n/// baml:$trace=bad()\nfunction h() -> int { 1 }\n"
    ));
}

#[test]
fn string_escapes_are_reported_where_the_literal_is() {
    // An expression offers a raw string as the fix; a type, a pattern and an
    // attribute argument do not; byte strings and backtick text have their
    // own rules; a raw literal has no escapes.
    insta::assert_snapshot!(tree(
        "function f(x: \"a\\d\") -> int {\n  let s = \"\\d\";\n  let b = b\"\\u{41}\u{e9}\";\n  let t = `a\\q${x}b\\z`;\n  let r = r\"\\d\";\n  match (x) { \"\\d\" => 1, _ => 2 }\n}\nclass C { @alias(\"\\d\") x: string }\n"
    ));
    // An unclosed literal has its missing closer as its one diagnostic.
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
    // On a class, a field, an enum, a variant, an alias, an interface method
    // signature and a `let`, a directive is an error with the wording of the
    // rowan lowering's check; a second trace hook and a malformed one are
    // reported by function name, or without one when the name is missing.
    insta::assert_snapshot!(tree(
        "/// baml:$trace=hook\nclass C {\n  //rust:allow_object_writes\n  x: int\n  /// baml:$trace=hook\n  function m(self) -> int { 1 }\n}\n//baml:trace_passthrough\nenum E {\n  //rust:async\n  A\n}\n/// baml:$trace=bad()\ntype T = int;\ninterface I {\n  //rust:allow_object_writes\n  function s(self) -> int;\n}\n//baml:nope\nlet g = 1;\n/// baml:$trace=a\n/// baml:$trace=b\nfunction f() -> int { 1 }\n/// baml:$trace=bad()\nfunction g() -> int { 1 }\n/// baml:$trace=bad()\nfunction () -> int { 1 }\n"
    ));
}

#[test]
fn attributes_precede_the_declaration_they_annotate() {
    // On lines of their own or on the declaration's, among its docs.
    insta::assert_snapshot!(tree(
        "/// doc\n@a.b(1)\n/// more\n@c\nclass C { @d x: int, @e @f y: int }\n@g\nenum E {\n  @h\n  A\n  @i B\n}\n@j\ninterface I {\n  @k\n  x: int\n}\n"
    ));
}

#[test]
fn an_attribute_before_what_takes_none_is_an_error() {
    insta::assert_snapshot!(tree(
        "@a\nfunction f() -> int { 1 }\n@b\ntype T = int\nclass C {\n  @c\n  function m(self) -> int { 1 }\n  x: int\n  @orphan\n}\n@d\nlet g = 1;\n@end\n"
    ));
}

#[test]
fn an_attribute_after_its_declaration_is_an_error() {
    // Never the next declaration's: that would move it silently.
    insta::assert_snapshot!(tree(
        "class C {\n  x: int @a(\"x\") @b,\n  y: int @c\n  z: int\n}\nenum E {\n  A @d\n  B\n}\ntype T = int @e\ninterface I {\n  function f(self) -> int @g\n  y: int\n}\nlet g = 1 @f\nclass D {}\n"
    ));
}

#[test]
fn block_attributes_are_removed() {
    // One error each, wherever they stand; the rest parses.
    insta::assert_snapshot!(tree(
        "@@dynamic\nclass C {\n  @@alias(\"c\")\n  x: int\n  @@last\n}\nenum E { A @@alias(\"e\") }\n/// doc\n@@alias(\"d\")\nfunction g() -> int { 1 }\n"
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

    // The `+` belongs to the binary expression; the whitespace before it to no node.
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
    // A range inside the `+`'s surrounding whitespace is covered by the sum.
    assert_eq!(index.covering_node(tree, range(start + 1, start + 1)), sum);
    // The whole text: the deepest node spanning its first and last owned
    // tokens is the one item, not the root (spans never include trivia).
    assert_eq!(index.covering_node(tree, range(0, text.len())), f);
    // Between `)` and `->`: the signature is the smallest node spanning both.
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

/// `value.upcast<Interface>()` is the interface view: written like a call,
/// its parentheses part of the expression. `upcast` is the operator only
/// before a `<` that any other name would read as type arguments; anywhere
/// else it is a member name, as `as` is.
#[test]
fn upcast_is_written_with_call_parentheses() {
    let accepted = parse(
        "function f(p: P, q: Q, y: int) -> int {\n  p.upcast<Named>().name;\n  self.upcast<I>().m();\n  g().upcast<Boxed<int>>();\n  q.upcast + q.upcast() + q.as + q.as();\n  h(q.upcast < y, y > p);\n  q.upcast < y\n}\n",
    );
    assert_eq!(accepted.errors, [], "the accepted spelling parses clean");
    let tree = accepted.tree.debug_tree();
    assert_eq!(tree.matches("UpcastExpr").count(), 3, "{tree}");
    // `q.upcast()`, `q.as()` and `h(…)` are calls, `h`'s arguments two
    // comparisons; the three views own their parentheses, so no call wraps
    // them.
    assert_eq!(tree.matches("CallExpr").count(), 5, "{tree}");
}

/// The spellings of the interface view that are rejected. Each reports
/// exactly once and stays an `UpcastExpr`, so its base and target are still
/// checked and nothing cascades:
///
/// - `value.upcast<T>` without the parentheses is told to add them;
/// - arguments between the parentheses are an error;
/// - the removed `value.as<T>`, with or without parentheses, is E0098 at its
///   `as`, and a base that is a path does not absorb `.as` as a segment.
///
/// Every message spells the replacement with the written type arguments.
#[test]
fn rejected_spellings_of_upcast_name_the_accepted_one() {
    use crate::ParseError;

    for (source, pointed_at, said) in [
        // No parentheses.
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
        // Parentheses never attach across a line break, as for a call.
        (
            "p.upcast<Named>\n  (1)",
            "upcast<Named>",
            "write `.upcast<Named>()` instead",
        ),
        // Arguments.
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

    for (source, said) in [
        ("p.as<Named>.name", "write `.upcast<Named>()` instead"),
        ("p.as<Named>().name", "write `.upcast<Named>()` instead"),
        ("self.as<I>.m()", "write `.upcast<I>()` instead"),
        (
            "a.b.as<Boxed<int>>",
            "write `.upcast<Boxed<int>>()` instead",
        ),
        (
            "g().as<Codec<Text, Output = string>>().decode(x)",
            "write `.upcast<Codec<Text, Output = string>>()` instead",
        ),
    ] {
        let text = format!("function f() -> int {{\n  {source}\n}}\n");
        let removed = parse(&text);
        let [ParseError::RemovedFeature { message, range }] = removed.errors.as_slice() else {
            panic!(
                "expected one removed-feature error for `{source}`, got {:#?}",
                removed.errors
            );
        };
        assert_eq!(&text[*range], "as", "`{source}`");
        assert!(message.contains(said), "`{source}`: {message}");
        assert_eq!(
            removed.tree.debug_tree().matches("UpcastExpr").count(),
            1,
            "`{source}`"
        );
    }
}

/// `upcast` is a keyword only in `.upcast<T>()`. Everywhere a plain word may
/// stand it reads as that word did before it was a token kind of its own: the
/// tree and the diagnostics of each source below are those of the same source
/// with an ordinary word in its place.
#[test]
fn upcast_is_an_ordinary_word_outside_the_view() {
    // The same length as `upcast`, so every range is comparable.
    const PLAIN: &str = "upcasx";
    let sources = [
        // `env.NAME`
        "function f() -> string { env.upcast }",
        "function f() -> string? { env.upcast ?? env.OTHER }",
        // bindings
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
        // parameters and arguments
        "function f(upcast: int) -> int { upcast }",
        "function f() -> int { g(upcast = 1) }",
        "function f() -> int { g(1, upcast = 1, other = 2) }",
        // fields
        "class C { upcast int }",
        "class C { upcast: int, other: string }",
        "class C { other: int, upcast: string? = null }",
        "function f() -> C { C { upcast: 1 } }",
        "function f(upcast: int) -> C { C { upcast, other: 2 } }",
        "function f(c: C) -> int { c.upcast + c?.upcast + c.upcast() }",
        "function f(c: C) -> int { c.upcast = 1; c.upcast += 1; c.upcast }",
        "interface I { upcast: int }",
        "class C { real: int, implements I { upcast as real } }",
        "class C { upcast: int, implements I { real as upcast } }",
        // functions and methods
        "function upcast() -> int { 1 }",
        "function upcast<T>(x: T) -> T { x }",
        "function f() -> int { upcast() + upcast(1) + upcast<int>(1) }",
        "class C { function upcast(self) -> int { 1 } }",
        "class C { function upcast<T>(self, x: T) -> T { x } }",
        "interface I { function upcast(self) -> int throws never }",
        "function f() -> int { C.upcast() + C.upcast }",
        // types and namespaces
        "class upcast { x int }",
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
        // enum variants
        "enum E { upcast, Other }",
        "enum E { Other upcast }",
        "function f() -> E { E.upcast }",
        "function f(e: E) -> int { match (e) { E.upcast => 1, _ => 0 } }",
        // map keys and other literals
        "function f() -> map<string, int> { { upcast: 1 } }",
        "function f() -> map<string, int> { map { upcast: 1, other: 2 } }",
        "function f(upcast: int) -> int[] { [upcast, upcast] }",
        "function f(upcast: string) -> string { `a ${upcast} b` }",
        // declarations with their own keywords
        "test upcast { }",
        "test \"t\" { let upcast = 1; assert.equal(upcast, 1) }",
        "function upcast(x: string) -> string { x }",
        "@upcast class C { @alias(upcast) x int }",
        "//baml:upcast\nfunction f() -> int { 1 }",
    ];
    let mut differences = String::new();
    for source in sources {
        let word = parse(&source.replace("upcast", PLAIN));
        let keyword = parse(source);
        let as_word = |text: String| {
            text.replace("Upcast \"upcast\"", &format!("Word \"{PLAIN}\""))
                .replace("upcast", PLAIN)
        };
        let expected = format!("{}{:#?}", word.tree.debug_tree(), word.errors);
        let found = as_word(format!(
            "{}{:#?}",
            keyword.tree.debug_tree(),
            keyword.errors
        ));
        if expected != found {
            let _ = writeln!(differences, "{source}");
        }
    }
    assert!(
        differences.is_empty(),
        "`upcast` does not read as a plain word in:\n{differences}"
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

    // `builtin` never takes a crate name.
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

    // Incomplete `let _:` reports a clean missing-pattern error.
    let missing_ty = parse("function g(v: int) -> int { match (v) { let _: => 1 } }\n");
    assert!(
        !missing_ty.errors.is_empty(),
        "expected parse error for incomplete `let _:`"
    );

    // Bare `_: Type` without `let` remains rejected.
    let bare_ascribed = parse("function g(v: int) -> int { match (v) { _: int => 1 } }\n");
    assert!(
        !bare_ascribed.errors.is_empty(),
        "expected parse error for bare `_: int` without `let`"
    );
}

#[test]
fn throws_and_implements_are_names_where_they_open_nothing() {
    for text in [
        // The shapes `baml.ast.Function` and `baml.ast.Class` are declared with.
        "class Function {\n  returns: Type\n  throws: Type?\n  body: Block\n}",
        "class Class {\n  methods: Function[]\n  implements: Implements[]\n  tags: Tag[]\n}",
        "class C { throws: int, implements: int }",
        "class C {\n  throws int\n  x: int\n}",
        "class C {\n  implements int\n  x: int\n}",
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
        assert!(
            tree(text).contains("ImplementsFor"),
            "{text}\n{}",
            tree(text)
        );
    }
}

#[test]
fn dollar_names_are_errors() {
    for text in [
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
    ] {
        let errors = errors(text);
        assert_eq!(
            errors
                .matches("`$x` is not a valid name: a name cannot start with `$`")
                .count(),
            1,
            "{text}\n{errors}"
        );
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
    let text = "macro function logged(f: baml.ast.Function) -> baml.ast.Item[] { [f] }\n\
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
}

#[test]
fn quoted_code_has_splices() {
    let text =
        "function f() -> int { let c = quote { let $x = g($y, $z.w); $body }; h(quote { }, c) }";
    assert_eq!(errors(text), "");
    assert_eq!(tree(text).matches("QuoteExpr").count(), 2);
    assert_eq!(errors("function f() -> int { quote { a } }"), "");
    // Braces with fields construct an object, and a body stays a body.
    assert!(!tree("function f() -> int { quote { a: 1 } }").contains("QuoteExpr"));
    assert!(!tree("function f() -> int { if quote { 1 } else { 2 } }").contains("QuoteExpr"));
    // A splice ends with the quote.
    assert!(errors("function f() -> int { g(quote { $x }, $y) }").contains("`$y` is not a valid"));
    assert!(errors("function f() -> int { quote { quote { 1 } } }").contains("inside another"));
}
