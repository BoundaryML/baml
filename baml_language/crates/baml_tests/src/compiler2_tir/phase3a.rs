use super::support::{make_db, render_tir};
use crate::engine::TestDbExt;

#[test]
fn backtick_llm_function_compiles_to_agent_loop() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
const MyClient = openai.ResponsesClient.new(model = "gpt-4o-mini", api_key = "k");

function Greet(name: string) -> string {
  client: MyClient
  prompt: `Hello ${name}!`
}
"#,
    );
    let tir = render_tir(&db, file);
    assert!(
        !tir.contains("!!"),
        "backtick LLM function should compile clean, got:\n{tir}"
    );
    assert!(
        tir.contains("Greet@spec") && tir.contains("FunctionSpec"),
        "the spec companion should build an ai.FunctionSpec, got:\n{tir}"
    );
}

#[test]
fn llm_companions_name_defaulted_spec_arguments() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
const MyClient = openai.ResponsesClient.new(model = "gpt-4o-mini", api_key = "k");

function Greet(name: string, suffix: string = "!") -> string {
  client: MyClient
  prompt: `Hello ${name}${suffix}`
}

function main() -> string {
  Greet@render_prompt("Ada").text()
}
"#,
    );

    let tir = render_tir(&db, file);
    assert!(
        !tir.contains("!!"),
        "defaulted LLM companions should compile without diagnostics:\n{tir}"
    );
    assert!(
        tir.contains("Greet@render_prompt(name: string, suffix: string = \"!\")")
            && tir.contains("Greet@build_request(name: string, suffix: string = \"!\", client:")
            && tir.contains("suffix = suffix"),
        "render-prompt/build-request companions must preserve the defaulted argument as named:\n{tir}"
    );
    assert!(
        tir.contains(
            "ai.Agent.new(client = client, on_event = on_event).run(Greet@spec(name, suffix = suffix), $trace = trace._passthrough()).value"
        ),
        "the direct-call companion must name the defaulted spec argument and thread on_event:\n{tir}"
    );
    let stream_call = tir
        .split("ai.stream.from_spec<")
        .nth(1)
        .unwrap_or_else(|| panic!("stream companion must call ai.stream.from_spec:\n{tir}"));
    let window = &stream_call[..stream_call.len().min(200)];
    assert!(
        window
            .contains("(Greet@spec(name, suffix = suffix), client = client, on_event = on_event, $trace = trace._passthrough())"),
        "the stream companion must pass spec, client, and on_event to from_spec:\n{tir}"
    );
}

#[test]
fn new_mode_failures_have_good_diagnostics() {
    let cases = [
        (
            "undef_var",
            "client: C",
            "prompt: `Hi ${nobody}!`",
            "unresolved name: nobody",
        ),
        (
            "ctx_bad_field",
            "client: C",
            "prompt: `${ctx.nope}`",
            "has no member `nope`",
        ),
        (
            "arith_type_err",
            "client: C",
            r#"prompt: `${1 + "a"}`"#,
            "operator `+`",
        ),
        (
            "removed_ctx_method",
            "client: C",
            "prompt: `${ctx.output_format_with(5)}`",
            "has no member `output_format_with`",
        ),
        (
            "bare_output_format",
            "client: C",
            "prompt: `${ctx.output_format}`",
            "`output_format` must be called; use `output_format()`",
        ),
        (
            "bad_client",
            "client: Nope",
            "prompt: `Hi ${name}!`",
            "unresolved name: Nope",
        ),
        (
            "for_non_iterable",
            "client: C",
            "prompt: `${for (let x in 5)}${x}${endfor}`",
            "cannot iterate over type `5`",
        ),
        (
            "for_body_type_err",
            "client: C",
            r#"prompt: `${for (let x in [1, 2])}${x + "a"}${endfor}`"#,
            "operator `+`",
        ),
        (
            "role_marker_requires_name",
            "client: C",
            "prompt: `${role()}hi`",
            "expected 1 argument(s), got 0",
        ),
    ];
    let mut db = make_db();
    for (label, client, body, expect_substr) in cases {
        let src = format!(
            "const C = openai.ResponsesClient.new(model = \"m\", api_key = \"k\");\n\nfunction Greet(name: string) -> string {{\n  {client}\n  {body}\n}}\n"
        );
        let file = db.file(format!("new_mode_{label}/test.baml"), &src);
        let tir = render_tir(&db, file);
        let diags: Vec<&str> = tir
            .lines()
            .map(str::trim_start)
            .filter(|l| l.starts_with("!!"))
            .collect();
        assert!(
            !diags.is_empty(),
            "[{label}] expected a diagnostic, got clean TIR:\n{tir}"
        );
        assert!(
            diags.iter().any(|d| d.contains(expect_substr)),
            "[{label}] expected a diagnostic containing {expect_substr:?}, got:\n{}",
            diags.join("\n")
        );
        assert!(
            !diags.iter().any(|d| d.starts_with("!! 0..0:")),
            "[{label}] a diagnostic collapsed to a 0..0 span (internal node leaked):\n{}",
            diags.join("\n")
        );
    }
}

#[test]
fn output_format_must_be_called_on_context_values() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function bare(render_ctx: ai.Context) -> string {
  `${render_ctx.output_format}`
}

function called(render_ctx: ai.Context) -> string {
  `${render_ctx.output_format()}`
}

function stringified(render_ctx: ai.Context) -> string {
  `${render_ctx.output_format.to_string()}`
}
"#,
    );
    let tir = render_tir(&db, file);
    let message = "`output_format` must be called; use `output_format()`";

    assert_eq!(
        tir.matches(message).count(),
        2,
        "bare output_format references should fail while calls remain valid:\n{tir}"
    );
}

#[test]
fn nested_lambda_diagnostic_has_real_span() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        "function f() -> () -> int throws never {\n  let g = () -> { let x: int = 5; let y: string = \"a\"; x + y }\n  g\n}\n",
    );
    let tir = render_tir(&db, file);
    let diag = tir
        .lines()
        .map(str::trim_start)
        .find(|l| l.starts_with("!!") && l.contains("operator `+`"))
        .unwrap_or_else(|| panic!("expected an operator `+` type error, got:\n{tir}"));
    assert!(
        !diag.starts_with("!! 0..0:"),
        "nested-lambda binary-op error must have a real span, got: {diag}"
    );
}

#[test]
fn union_normalization_deduplicates() {
    let mut db = make_db();
    let file = db.file("test.baml", "function f(x: int | int) -> int { return x; }");
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.f(x: int | int) -> int throws never {
      { : never
        return x : int
      }
    }
    ");
}

#[test]
fn union_normalization_alias() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        "type A = int | string\nfunction f(x: A) -> string { return x; }",
    );
    insta::assert_snapshot!(render_tir(&db, file), @"
    type user.A = int | string
    function user.f(x: user.A) -> string throws never {
      { : never
        return x : user.A
      }
      !! 58..59: type mismatch: expected string, got A
    }
    ");
}

#[test]
fn unknown_type_in_param() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        "function f(x: Nonexistent) -> int { return 0; }",
    );
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.f(x: !error) -> int throws never {
      { : never
        return 0 : 0
      }
      !! 14..25: unresolved type: Nonexistent
    }
    ");
}

#[test]
fn unknown_type_in_return() {
    let mut db = make_db();
    let file = db.file("test.baml", "function f() -> DoesNotExist { return 0; }");
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.f() -> !error throws never {
      { : never
        return 0 : 0
      }
      !! 16..28: unresolved type: DoesNotExist
    }
    ");
}

#[test]
fn unresolved_variable() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        "function f() -> int { return nonexistent_var; }",
    );
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.f() -> int throws never {
      { : never
        return nonexistent_var : !error
      }
      !! 29..44: unresolved name: nonexistent_var
    }
    ");
}

#[test]
fn unresolved_variable_in_let() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        "function f() -> int { let x = unknown_thing; return x; }",
    );
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.f() -> int throws never {
      { : never
        let x = unknown_thing : !error
        return x : !error
      }
      !! 30..43: unresolved name: unknown_thing
    }
    ");
}

#[test]
fn class_property_shorthand_suggests_explicit_mapping_for_nearby_variable() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
class Config { options string }
function build(option: string) -> Config {
  Config { options }
}
"#,
    );
    let tir = render_tir(&db, file);
    assert!(
        tir.contains(
            "property shorthand `options` requires an in-scope value named `options`. Did you \
             mean `options: option`?"
        ),
        "expected a shorthand-specific near-match diagnostic, got:\n{tir}"
    );
    assert!(
        !tir.contains("unresolved name: options"),
        "shorthand should not fall back to the generic unresolved-name diagnostic:\n{tir}"
    );
}

#[test]
fn quoted_key_matching_value_name_is_not_property_shorthand() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function build(v: string?) -> map<string, string> {
  if let other: string = v { { "key": key } } else { {} }
}
"#,
    );
    let tir = render_tir(&db, file);
    assert!(
        tir.contains("unresolved name: key"),
        "a quoted entry with an unbound value is a plain unresolved name, got:\n{tir}"
    );
    assert!(
        !tir.contains("property shorthand"),
        "a quoted key is not shorthand and must not draw the shorthand diagnostic:\n{tir}"
    );
}

#[test]
fn class_property_shorthand_suggests_a_pattern_binder() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
class Config { options string }
function build(v: string?) -> Config {
  if let option: string = v { Config { options } } else { Config { options: "" } }
}
"#,
    );
    let tir = render_tir(&db, file);
    assert!(
        tir.contains(
            "property shorthand `options` requires an in-scope value named `options`. Did you \
             mean `options: option`?"
        ),
        "expected the `if let` binder as a near match, got:\n{tir}"
    );
}

#[test]
fn class_property_shorthand_in_parameter_default_uses_structural_syntax() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
class Config { options string }
function build(option: string, config: Config = Config { options }) -> Config {
  config
}
"#,
    );
    let tir = render_tir(&db, file);
    assert!(
        tir.contains(
            "property shorthand `options` requires an in-scope value named `options`. Did you \
             mean `options: option`?"
        ),
        "expected a shorthand diagnostic in the parameter-default arena, got:\n{tir}"
    );
}

#[test]
fn class_property_shorthand_uses_the_value_expression_scope() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
class Config { options string }
function build(input: string?) -> Config {
  if let option: string = input {
    Config { options }
  } else {
    Config { options: "" }
  }
}
"#,
    );
    let tir = render_tir(&db, file);
    assert!(
        tir.contains(
            "property shorthand `options` requires an in-scope value named `options`. Did you \
             mean `options: option`?"
        ),
        "expected the if-let binding in shorthand suggestions, got:\n{tir}"
    );
}

#[test]
fn explicit_quoted_map_key_is_not_property_shorthand() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function build() -> map<string, string> {
  { "options": options }
}
"#,
    );
    let tir = render_tir(&db, file);
    assert!(
        tir.contains("unresolved name: options"),
        "expected the ordinary unresolved-name diagnostic, got:\n{tir}"
    );
    assert!(
        !tir.contains("property shorthand"),
        "an explicit quoted key must not use shorthand diagnostics:\n{tir}"
    );
}

#[test]
fn class_property_shorthand_suggests_field_to_variable_mapping() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
class Config { options string }
function build(option: string) -> Config {
  Config { option }
}
"#,
    );
    let tir = render_tir(&db, file);
    assert!(
        tir.contains(
            "class `Config` has no field `option` for property shorthand. Did you mean \
             `options: option`?"
        ),
        "expected an exact-field-name shorthand diagnostic, got:\n{tir}"
    );
    assert!(
        !tir.contains("unresolved name: option"),
        "the shorthand value resolves; only the class-field mismatch should be diagnosed:\n{tir}"
    );
}

#[test]
fn explicit_unknown_class_field_is_rejected() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
class Config { goodField int }
function build() -> Config {
  Config { badField: 5 }
}
"#,
    );
    let tir = render_tir(&db, file);
    assert!(
        tir.contains("class `Config` has no field `badField`"),
        "expected an unknown-field diagnostic for an explicit property, got:\n{tir}"
    );
    assert!(
        !tir.contains("property shorthand"),
        "explicit properties should use the general unknown-field diagnostic:\n{tir}"
    );
}

#[test]
fn explicit_same_name_unknown_class_field_is_not_shorthand() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
class Config { goodField int }
function build(badField: int) -> Config {
  Config { badField: badField }
}
"#,
    );
    let tir = render_tir(&db, file);
    assert!(
        tir.contains("class `Config` has no field `badField`"),
        "expected an unknown-field diagnostic, got:\n{tir}"
    );
    assert!(
        !tir.contains("property shorthand"),
        "an explicit same-name field must not use shorthand diagnostics:\n{tir}"
    );
}

#[test]
fn inferred_object_rejects_explicit_unknown_class_field() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
class Config { goodField int }
function build() -> Config {
  let config = Config { badField: 5 };
  config
}
"#,
    );
    let tir = render_tir(&db, file);
    assert!(
        tir.contains("class `Config` has no field `badField`"),
        "expected inference to diagnose an explicit unknown field, got:\n{tir}"
    );
    assert!(
        !tir.contains("property shorthand"),
        "explicit properties should use the general unknown-field diagnostic:\n{tir}"
    );
}

#[test]
fn unresolved_function_call_reports_callee_span() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function Main() -> int {
  MissingFunction(1)
}
"#,
    );
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.Main() -> int throws never {
      { : !error
        MissingFunction(1) : !error
      }
      !! 28..43: unresolved name: MissingFunction
    }
    ");
}

#[test]
fn unresolved_function_call_in_testset_reports_call_site_span() {
    let mut db = make_db();
    let source = r#"
function ReviewInvoicee() -> int {
  1
}

testset "invoice pipeline" {
  test "full pipeline report" {
    assert.equal(ReviewInvoice(), 1);
  }
}
"#;
    db.file("test.baml", source);

    let diagnostics = baml_db::collect_compiler2_diagnostics(&db);
    let unresolved = diagnostics
        .iter()
        .filter(|diag| {
            diag.id == baml_compiler_diagnostics::DiagnosticId::UnknownVariable
                && diag.message.contains("`ReviewInvoice`")
        })
        .collect::<Vec<_>>();
    assert_eq!(
        unresolved.len(),
        1,
        "expected one unresolved ReviewInvoice diagnostic, got:\n{diagnostics:#?}"
    );
    let span = unresolved[0]
        .primary_span()
        .expect("unresolved name diagnostic should have a primary span");
    assert_ne!(
        u32::from(span.range.start()),
        u32::from(span.range.end()),
        "unresolved name diagnostic should not have an empty span:\n{diagnostics:#?}"
    );
    assert_ne!(
        u32::from(span.range.start()),
        0,
        "unresolved name diagnostic should not point at 0..0:\n{diagnostics:#?}"
    );
    let start = usize::from(span.range.start());
    let end = usize::from(span.range.end());
    assert_eq!(
        &source[start..end],
        "ReviewInvoice",
        "unresolved name diagnostic should point at the missing callee name:\n{diagnostics:#?}"
    );
}

#[test]
fn optional_params_accept_omission_and_named_override() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function search(query: string, max: int = 10) -> string { query }
function f() -> string {
    let a = search("cats")
    return search("dogs", max = 5)
}
"#,
    );
    let tir = render_tir(&db, file);
    insta::assert_snapshot!("optional_params_accept_omission_and_named_override", tir);
    assert!(
        tir.contains("function user.search(query: string, max: int = 10) -> string"),
        "{tir}"
    );
    assert!(tir.contains("let a = search(\"cats\") : string"), "{tir}");
    assert!(
        tir.contains("return search(\"dogs\", max = 5) : string"),
        "{tir}"
    );
    assert!(!tir.contains("!!"), "unexpected diagnostics:\n{tir}");
}

#[test]
fn llm_client_override_argument_is_callable_on_function() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r##"
const DefaultClient = openai.ResponsesClient.new(model = "gpt-4o-mini", api_key = "default-key");
const OverrideClient = openai.ResponsesClient.new(model = "gpt-4o-mini", api_key = "override-key");

function Ask(input: string) -> string {
  client: DefaultClient
  prompt: `${input}`
}

function call_overrides() -> string {
  let answer = Ask("hello", client = OverrideClient)
  answer
}
"##,
    );
    let tir = render_tir(&db, file);

    assert!(
        tir.contains("function user.Ask(input: string, client: ai.Client | null = null, on_event:"),
        "{tir}"
    );
    assert!(
        tir.contains(r#"Ask("hello", client = OverrideClient) : string"#),
        "{tir}"
    );
    assert!(!tir.contains("!!"), "unexpected diagnostics:\n{tir}");
}

#[test]
fn raw_generic_constructor_infers_typevar_from_field_value() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
class Box<T> {
  value T
  function unwrap(self) -> T { self.value }
}

function f() -> int {
  let b = Box { value: 42 }
  let get = b.unwrap
  get()
}
"#,
    );
    let tir = render_tir(&db, file);
    assert!(
        tir.contains("let b = Box { value: 42 } : user.Box"),
        "{tir}"
    );
    assert!(tir.contains("get() : int"), "{tir}");
    assert!(!tir.contains("!!"), "unexpected diagnostics:\n{tir}");
}

#[test]
fn misspelled_explicit_constructor_in_checked_context_errors() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
class ValidationIssue {
  path string
  severity string
  message string
}

function f() -> ValidationIssue[] {
  [
    ValidationIssu {
      path: "due_date",
      severity: "warn",
      message: "missing due date",
    },
  ]
}
"#,
    );
    let tir = render_tir(&db, file);
    let unresolved_count = tir.matches("unresolved type: ValidationIssu").count();
    assert!(
        unresolved_count == 1,
        "expected misspelled explicit constructor to error, got:\n{tir}"
    );
}

#[test]
fn optional_param_call_binding_diagnostics() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function search(query: string, max: int = 10) -> string { query }
function positional_default() -> string { search("cats", 5) }
function positional_after_named() -> string { search(query = "cats", 5) }
function duplicate_named() -> string { search(query = "cats", max = 1, max = 2) }
function unknown_named() -> string { search(q = "cats") }
function positional_then_same_named() -> string { search("cats", query = "dogs") }
"#,
    );
    let tir = render_tir(&db, file);
    insta::assert_snapshot!("optional_param_call_binding_diagnostics", tir);
    assert!(tir.contains("defaulted parameter `max` must be passed by name"));
    assert!(tir.contains("positional arguments cannot appear after named arguments"));
    assert_eq!(tir.matches("duplicate named argument `max`").count(), 1);
    assert_eq!(tir.matches("duplicate named argument `query`").count(), 1);
    assert!(tir.contains("unknown named argument `q`"));
    assert!(tir.contains("missing required argument `query`"));
}

#[test]
fn optional_param_default_declaration_diagnostics() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function type_mismatch(a: int = "bad") -> int { a }
function forward_ref(a: int = b, b: int = 1) -> int { a }
function forward_ref_in_match(seed: int, a: int = match (seed) { 1 => b, _ => 0 }, b: int = 1) -> int { a }
function required_after_default(a: int = 1, b: int) -> int { b }
"#,
    );
    let tir = render_tir(&db, file);
    insta::assert_snapshot!("optional_param_default_declaration_diagnostics", tir);
    assert!(tir.contains("type mismatch: expected int, got \"bad\""));
    assert!(tir.contains("default for parameter `a` cannot reference later parameter `b`"));
    assert!(tir.contains("function user.forward_ref_in_match"));
    assert!(tir.contains("required parameter `b` cannot appear after a defaulted parameter"));
}

#[test]
fn optional_param_default_forward_reference_checks_lambda_bodies() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function lambda_capture_later_param(a: int = { let f = () -> int { b }; f() }, b: int = 1) -> int { a }
"#,
    );
    let tir = render_tir(&db, file);
    insta::assert_snapshot!(
        "optional_param_default_forward_reference_checks_lambda_bodies",
        tir.as_str()
    );
    assert!(
        tir.contains("default for parameter `a` cannot reference later parameter `b`"),
        "{tir}"
    );
}

#[test]
fn self_param_default_reports_single_semantic_error() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
class Counter {
  value int

  function Current(self = null) -> int {
    self.value
  }
}
"#,
    );
    let tir = render_tir(&db, file);
    assert_eq!(tir.matches("`self` cannot have a default value").count(), 1);
    assert!(
        !tir.contains("type mismatch: expected user.Counter, got null"),
        "{tir}"
    );
}

#[test]
fn too_many_args() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        "function add(a: int, b: int) -> int { return a + b; }\nfunction f() -> int { return add(1, 2, 3); }",
    );
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.add(a: int, b: int) -> int throws never {
      { : never
        return a + b : int
      }
    }
    function user.f() -> int throws never {
      { : never
        return add(1, 2, 3) : int
      }
      !! 83..95: expected 2 argument(s), got 3
    }
    ");
}

#[test]
fn too_few_args() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        "function add(a: int, b: int) -> int { return a + b; }\nfunction f() -> int { return add(1); }",
    );
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.add(a: int, b: int) -> int throws never {
      { : never
        return a + b : int
      }
    }
    function user.f() -> int throws never {
      { : never
        return add(1) : int
      }
      !! 83..89: expected 2 argument(s), got 1
    }
    ");
}

#[test]
fn calling_non_function() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        "function f() -> int { let x = 42; return x(1); }",
    );
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.f() -> int throws never {
      { : never
        let x = 42 : 42 -> int
        return x(1) : !error
      }
      !! 41..42: `int` is not a function — it cannot be called
    }
    ");
}

#[test]
fn calling_class_as_function() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        "class Foo { name string }\nfunction f() -> int { return Foo(1); }",
    );
    insta::assert_snapshot!(render_tir(&db, file), @"
    class user.Foo {
      name: string
    }
    function user.f() -> int throws never {
      { : never
        return Foo(1) : !error
      }
      !! 55..58: unresolved name: Foo
    }
    ");
}

#[test]
fn missing_return() {
    let mut db = make_db();
    let file = db.file("test.baml", "function f() -> int { let x = 1; }");
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.f() -> int throws never {
      { : !error
        let x = 1 : 1 -> int
      }
      !! 20..34: expected `int`, but this block ends without a value
    }
    ");
}

#[test]
fn block_ending_in_stmt() {
    let mut db = make_db();
    let file = db.file("test.baml", "function f() -> string { let x = \"hello\"; }");
    insta::assert_snapshot!(render_tir(&db, file), @r#"
    function user.f() -> string throws never {
      { : !error
        let x = "hello" : "hello" -> string
      }
      !! 23..43: expected `string`, but this block ends without a value
    }
    "#);
}

#[test]
fn invalid_binary_op_string_minus_int() {
    let mut db = make_db();
    let file = db.file("test.baml", "function f() -> int { return \"hello\" - 5; }");
    insta::assert_snapshot!(render_tir(&db, file), @r#"
    function user.f() -> int throws never {
      { : never
        return "hello" - 5 : !error
      }
      !! 29..40: operator `-` cannot be applied to `"hello"` and `5`
    }
    "#);
}

#[test]
fn invalid_binary_op_bool_add() {
    let mut db = make_db();
    let file = db.file("test.baml", "function f() -> int { return true + false; }");
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.f() -> int throws never {
      { : never
        return true + false : !error
      }
      !! 29..41: operator `+` cannot be applied to `true` and `false`
    }
    ");
}

#[test]
fn invalid_binary_op_float_plus_bigint() {
    let mut db = make_db();
    let file = db.file("test.baml", "function f() -> bigint { return 1.5 + 100n; }");
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.f() -> bigint throws never {
      { : never
        return 1.5 + 100n : !error
      }
      !! 32..42: operator `+` cannot be applied to `1.5` and `100n`
    }
    ");
}

#[test]
fn invalid_binary_op_bigint_plus_float() {
    let mut db = make_db();
    let file = db.file("test.baml", "function f() -> bigint { return 100n + 1.5; }");
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.f() -> bigint throws never {
      { : never
        return 100n + 1.5 : !error
      }
      !! 32..42: operator `+` cannot be applied to `100n` and `1.5`
    }
    ");
}

#[test]
fn compound_assign_float_plus_string_is_rejected_in_tir() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f() -> float {
  let g = 3.5;
  g += "add";
  g
}
"#,
    );
    let tir = render_tir(&db, file);
    assert!(
        tir.contains("operator `+` cannot be applied") && tir.contains("and `\"add\"`"),
        "expected compound assignment to fail during TIR inference:\n{tir}"
    );
}

#[test]
fn invalid_binary_op_float_lt_bigint() {
    let mut db = make_db();
    let file = db.file("test.baml", "function f() -> bool { return 1.5 < 100n; }");
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.f() -> bool throws never {
      { : never
        return 1.5 < 100n : bool
      }
      !! 30..40: cannot order `1.5` and `100n` with `<`: ordering requires both operands to have the same type
    }
    ");
}

#[test]
fn bigint_eq_float_permitted() {
    let mut db = make_db();
    let file = db.file("test.baml", "function f() -> bool { return 100n == 1.5; }");
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.f() -> bool throws never {
      { : never
        return 100n == 1.5 : bool
      }
    }
    ");
}

#[test]
fn ordering_unrelated_classes_is_error() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        "class Dog { name string }\nclass Cat { name string }\n\
         function f(a: Dog, b: Cat) -> bool { return a < b; }",
    );
    let tir = render_tir(&db, file);
    assert!(
        tir.contains("cannot order `Dog` and `Cat`"),
        "expected OrderingDifferentTypes, got:\n{tir}"
    );
}

#[test]
fn ordering_subtype_related_is_error() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        "function f(a: int, b: int?) -> bool { return a < b; }",
    );
    let tir = render_tir(&db, file);
    assert!(
        tir.contains("ordering requires both operands to have the same type"),
        "expected OrderingDifferentTypes, got:\n{tir}"
    );
}

#[test]
fn ordering_non_compare_class_is_error() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        "class Widget { id int }\n\
         function f(a: Widget, b: Widget) -> bool { return a < b; }",
    );
    let tir = render_tir(&db, file);
    assert!(
        tir.contains("`Widget` does not implement `Compare`"),
        "expected OrderingRequiresCompare, got:\n{tir}"
    );
}

#[test]
fn equality_disjoint_types_warns_always_false() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        "function f(a: int, b: string) -> bool { return a == b; }",
    );
    let tir = render_tir(&db, file);
    assert!(
        tir.contains("share no value, so this comparison is always false"),
        "expected ComparisonAlwaysDisjoint warning, got:\n{tir}"
    );
}

#[test]
#[ignore = "`Array.filled` mutable-literal aliasing warning is not yet implemented. Un-ignore when the warning lands."]
fn array_filled_with_mutable_literal_warns_aliasing() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"function f() -> int {
  let rows = baml.Array.filled(3, [0])
  return rows.length()
}"#,
    );
    let tir = render_tir(&db, file);
    assert!(
        tir.contains("reuses the same mutable value in every slot"),
        "expected Array.filled aliasing warning, got:\n{tir}"
    );
    assert!(
        tir.contains("??"),
        "expected warning marker for mutable literal aliasing, got:\n{tir}"
    );
}

#[test]
fn array_filled_with_primitive_value_has_no_aliasing_warning() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"function f() -> int {
  let xs = baml.Array.filled(3, 0)
  return xs.length()
}"#,
    );
    let tir = render_tir(&db, file);
    assert!(
        !tir.contains("reuses the same mutable value"),
        "did not expect mutable-value aliasing warning, got:\n{tir}"
    );
}

#[test]
#[ignore = "`Array.filled` mutable-literal aliasing warning is not yet implemented. Un-ignore when the warning lands."]
fn array_filled_with_map_literal_warns_aliasing() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"function f() -> int {
  let rows = baml.Array.filled(3, {})
  return rows.length()
}"#,
    );
    let tir = render_tir(&db, file);
    assert!(
        tir.contains("reuses the same mutable value in every slot"),
        "expected Array.filled map-literal aliasing warning, got:\n{tir}"
    );
    assert!(
        tir.contains("??"),
        "expected warning marker for map-literal aliasing, got:\n{tir}"
    );
}

#[test]
#[ignore = "`Array.filled` mutable-literal aliasing warning is not yet implemented. Un-ignore when the warning lands."]
fn array_filled_with_class_instance_literal_warns_aliasing() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"class Cell { n int }
function f() -> int {
  let rows = baml.Array.filled(3, Cell { n: 0 })
  return rows.length()
}"#,
    );
    let tir = render_tir(&db, file);
    assert!(
        tir.contains("reuses the same mutable value in every slot"),
        "expected Array.filled class-instance aliasing warning, got:\n{tir}"
    );
    assert!(
        tir.contains("??"),
        "expected warning marker for class-instance aliasing, got:\n{tir}"
    );
}

#[test]
#[ignore = "`Array.filled` mutable-literal aliasing warning is not yet implemented. Un-ignore when the warning lands."]
fn array_filled_named_value_arg_warns_aliasing() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"function f() -> int {
  let rows = baml.Array.filled(3, value = [0])
  return rows.length()
}"#,
    );
    let tir = render_tir(&db, file);
    assert!(
        tir.contains("reuses the same mutable value in every slot"),
        "expected Array.filled named-`value` aliasing warning, got:\n{tir}"
    );
    assert!(
        tir.contains("??"),
        "expected warning marker for named-`value` aliasing, got:\n{tir}"
    );
}

#[test]
fn aliased_float_plus_bigint_is_rejected() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        "type FF = float\nfunction f(x: FF) -> bigint { return x + 100n; }",
    );
    let tir = render_tir(&db, file);
    assert!(
        tir.contains("operator `+` cannot be applied"),
        "expected InvalidBinaryOp diagnostic, got:\n{tir}"
    );
}

#[test]
fn aliased_int_arithmetic_resolves_to_int() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        "type II = int\nfunction f(x: II, y: int) -> int { return x + y; }",
    );
    let tir = render_tir(&db, file);
    assert!(
        !tir.contains("!!"),
        "aliased int arithmetic should compile cleanly, got:\n{tir}"
    );
    assert!(
        tir.contains("return x + y : int"),
        "expected `int` result type, got:\n{tir}"
    );
}

#[test]
fn invalid_unary_op_neg_string() {
    let mut db = make_db();
    let file = db.file("test.baml", "function f() -> int { return -\"hello\"; }");
    insta::assert_snapshot!(render_tir(&db, file), @r#"
    function user.f() -> int throws never {
      { : never
        return Neg "hello" : !error
      }
      !! 30..37: operator `-` cannot be applied to `"hello"`
    }
    "#);
}

#[test]
fn indexing_bool() {
    let mut db = make_db();
    let file = db.file("test.baml", "function f(x: bool) -> int { return x[0]; }");
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.f(x: bool) -> int throws never {
      { : never
        return x[0] : !error
      }
      !! 36..40: type `bool` is not indexable
    }
    ");
}

#[test]
fn indexing_int() {
    let mut db = make_db();
    let file = db.file("test.baml", "function f(x: int) -> int { return x[0]; }");
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.f(x: int) -> int throws never {
      { : never
        return x[0] : !error
      }
      !! 35..39: type `int` is not indexable
    }
    ");
}

#[test]
fn float_literal_in_annotation() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        "function f(x: 3.14 | 2.72) -> float { return x; }",
    );
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.f(x: 3.14 | 2.72) -> float throws never {
      { : never
        return x : 2.72 | 3.14
      }
    }
    ");
}

#[test]
fn if_without_else_is_refused_where_optional_is_expected() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        "function f(x: bool) -> int? { return if (x) { 5 }; }",
    );
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.f(x: bool) -> int | null throws never {
      { : never
        return : !error
          if (x : bool) : !error
            { : 5
              5 : 5
            }
      }
      !! 37..49: expected `int | null`, but an `if` without `else` evaluates to `null`; add an `else` branch
    }
    block user.f {
    }
    ");
}

#[test]
fn if_without_else_branch_cannot_produce_a_value() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        "function f(x: bool) -> int { let y = if (x) { 5 }; return y ?? 0; }",
    );
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.f(x: bool) -> int throws never {
      { : never
        let y = : !error
          if (x : bool) : !error
            { : 5
              5 : 5
            }
        return y ?? 0 : 0 | !error
      }
      !! 46..47: an `if` without `else` evaluates to `null`, so its branch cannot produce `5`; add an `else` branch
    }
    block user.f {
    }
    ");
}

#[test]
fn match_enum_variants() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"enum Color { Red
Green
Blue }
function f(x: Color) -> string {
  return match (x) {
    Color.Red => "red"
    Color.Green => "green"
    Color.Blue => "blue"
  };
}"#,
    );
    insta::assert_snapshot!(render_tir(&db, file), @r#"
    enum user.Color
    function user.f(x: user.Color) -> string throws never {
      { : never
        return : "blue" | "green" | "red"
          match (x : user.Color) : "blue" | "green" | "red"
            Color.Red =>
              "red" : "red"
            Color.Green =>
              "green" : "green"
            Color.Blue =>
              "blue" : "blue"
      }
    }
    "#);
}

#[test]
fn match_catch_all() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"function f(x: int) -> int {
  return match (x) {
    let y => y + 1
  };
}"#,
    );
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.f(x: int) -> int throws never {
      { : never
        return : int
          match (x : int) : int
            y =>
              y + 1 : int
      }
    }
    ");
}

#[test]
fn union_field_access_without_interface_is_rejected() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"class Cat { name string
legs int }
class Dog { name string
legs int }
function f(x: Cat | Dog) -> string { return x.name; }"#,
    );
    insta::assert_snapshot!(render_tir(&db, file), @"
    class user.Cat {
      name: string
      legs: int
    }
    class user.Dog {
      name: string
      legs: int
    }
    function user.f(x: user.Cat | user.Dog) -> string throws never {
      { : never
        return x.name : !error
      }
      !! 114..120: type `Cat | Dog` has no member `name`: its members implement no common interface that declares `name`
    }
    ");
}

#[test]
fn union_field_access_missing_on_some() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"class Cat { name string
whiskers int }
class Dog { name string
tail bool }
function f(x: Cat | Dog) -> int { return x.whiskers; }"#,
    );
    insta::assert_snapshot!(render_tir(&db, file), @"
    class user.Cat {
      name: string
      whiskers: int
    }
    class user.Dog {
      name: string
      tail: bool
    }
    function user.f(x: user.Cat | user.Dog) -> int throws never {
      { : never
        return x.whiskers : !error
      }
      !! 116..126: type `Cat | Dog` has no member `whiskers`: its members implement no common interface that declares `whiskers`
    }
    ");
}

#[test]
fn union_field_access_missing_on_one_of_three() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"class A { name string }
class B { name string }
class C { age int }
function f(x: A | B | C) -> string { return x.name; }"#,
    );
    insta::assert_snapshot!(render_tir(&db, file), @"
    class user.A {
      name: string
    }
    class user.B {
      name: string
    }
    class user.C {
      age: int
    }
    function user.f(x: user.A | user.B | user.C) -> string throws never {
      { : never
        return x.name : !error
      }
      !! 112..118: type `A | B | C` has no member `name`: its members implement no common interface that declares `name`
    }
    ");
}

#[test]
fn union_field_access_missing_on_two_of_three() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"class A { name string }
class B { age string }
class C { age int }
function f(x: A | B | C) -> string { return x.name; }"#,
    );
    insta::assert_snapshot!(render_tir(&db, file), @"
    class user.A {
      name: string
    }
    class user.B {
      age: string
    }
    class user.C {
      age: int
    }
    function user.f(x: user.A | user.B | user.C) -> string throws never {
      { : never
        return x.name : !error
      }
      !! 111..117: type `A | B | C` has no member `name`: its members implement no common interface that declares `name`
    }
    ");
}

#[test]
fn union_field_access_different_types() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"class A { value int }
class B { value string }
function f(x: A | B) -> string { return x.value; }"#,
    );
    insta::assert_snapshot!(render_tir(&db, file), @"
    class user.A {
      value: int
    }
    class user.B {
      value: string
    }
    function user.f(x: user.A | user.B) -> string throws never {
      { : never
        return x.value : !error
      }
      !! 87..94: type `A | B` has no member `value`: its members implement no common interface that declares `value`
    }
    ");
}

#[test]
fn union_field_assignment_without_interface_is_rejected() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"class A { value int }
class B { value string }
function f(x: A | B) -> int {
  x.value = 1;
  return 0;
}"#,
    );
    let tir = render_tir(&db, file);
    assert!(
        tir.contains(
            "type `A | B` has no member `value`: its members implement no common interface that declares `value`"
        ),
        "{tir}"
    );
}

#[test]
fn union_field_access_optional_member() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"class A { name string }
class B { name string }
function f(x: A | B | null) -> string { return x.name; }"#,
    );
    insta::assert_snapshot!(render_tir(&db, file), @"
    class user.A {
      name: string
    }
    class user.B {
      name: string
    }
    function user.f(x: user.A | user.B | null) -> string throws never {
      { : never
        return x.name : !error
      }
      !! 95..101: type `A | B | null` has no member `name`: its members implement no common interface that declares `name`
    }
    ");
}

#[test]
fn null_coalesce_unwraps_optional() {
    let mut db = make_db();
    let file = db.file("test.baml", "function f(x: int?) -> int { x ?? 0 }");
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.f(x: int | null) -> int throws never {
      { : int
        x ?? 0 : int
      }
    }
    ");
}

#[test]
fn null_coalesce_with_variable_default() {
    let mut db = make_db();
    let file = db.file("test.baml", "function f(x: int?, y: int) -> int { x ?? y }");
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.f(x: int | null, y: int) -> int throws never {
      { : int
        x ?? y : int
      }
    }
    ");
}

#[test]
fn null_coalesce_with_string() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"function f(name: string?) -> string { let x = "Anonymous"; name ?? x }"#,
    );
    insta::assert_snapshot!(render_tir(&db, file), @r#"
    function user.f(name: string | null) -> string throws never {
      { : string
        let x = "Anonymous" : "Anonymous" -> string
        name ?? x : string
      }
    }
    "#);
}

#[test]
fn optional_field_access() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
class User { name string }
function f(u: User?) -> string? { u?.name }
"#,
    );
    insta::assert_snapshot!(render_tir(&db, file));
}

#[test]
fn optional_chaining_with_null_coalesce() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
class User { name string }
function f(u: User?, fallback: string) -> string { u?.name ?? fallback }
"#,
    );
    insta::assert_snapshot!(render_tir(&db, file));
}

#[test]
fn chained_optional_field_access() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
class Address { street string }
class User { address Address? }
function f(u: User?) -> string? { u?.address?.street }
"#,
    );
    insta::assert_snapshot!(render_tir(&db, file));
}

#[test]
fn optional_method_call_basic() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
class User {
    function getName(self) -> string { self.name }
    name string
}
function f(u: User?) -> string? { u?.getName() }
"#,
    );
    insta::assert_snapshot!(render_tir(&db, file));
}

#[test]
fn optional_call_chain_continues() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
class User { name string }
function f(callback: (() -> User throws never)?) -> string? {
    callback?.()?.name
}
"#,
    );
    insta::assert_snapshot!(render_tir(&db, file));
}

#[test]
fn optional_field_access_through_optional_alias() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
class User { name string }
type MaybeUser = User?
function f(u: MaybeUser) -> string? { u?.name }
"#,
    );
    insta::assert_snapshot!(render_tir(&db, file));
}

#[test]
fn optional_index_through_optional_alias() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
type MaybeInts = int[]?
function f(xs: MaybeInts) -> int? { xs?.[0] }
"#,
    );
    insta::assert_snapshot!(render_tir(&db, file));
}

#[test]
fn void_function_basic() {
    let mut db = make_db();
    let file = db.file("test.baml", "function f() -> void { }");
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.f() -> null throws never {
      { : null
      }
    }
    ");
}

#[test]
fn void_function_bare_return() {
    let mut db = make_db();
    let file = db.file("test.baml", "function f() -> void { return; }");
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.f() -> null throws never {
      { : never
        return
      }
    }
    ");
}

#[test]
fn non_void_lambda_bare_return_is_rejected() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        "function f() -> bool { let g = () -> int { return; }; true }",
    );
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.f() -> bool throws never {
      { : true
        let g = : () -> int throws never
          () -> int { ... } : () -> int throws never
            {
              return
            }
        true : true
      }
      !! 43..50: expected a value of type `int`, but a bare `return` returns `null`
    }
    lambda user.f {
    }
    ");
}

#[test]
fn contextual_nested_generic_bare_return_is_rejected_after_inference() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
class Pair<A, B> {
  first A
  second B
}

function accept<T>(callback: () -> Pair<T, int>, value: T) -> bool { true }

function f() -> bool {
  accept(() -> { return; }, "later evidence")
}
"#,
    );
    let tir = render_tir(&db, file);
    assert!(
        tir.contains(
            "expected a value of type `Pair<string, int>`, but a bare `return` returns `null`"
        ),
        "{tir}"
    );
}

#[test]
fn contextual_generic_bare_return_accepts_unit_after_inference() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function accept<T>(callback: () -> T, value: T) -> bool { true }

function f() -> bool {
  accept(() -> { return; }, null)
}
"#,
    );
    let tir = render_tir(&db, file);
    assert!(!tir.contains("!!"), "{tir}");
}

#[test]
fn lambda_return_mismatch_uses_lambda_contract() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"function f() -> bool {
  let g = () -> int { return "wrong" }
  true
}"#,
    );
    insta::assert_snapshot!(render_tir(&db, file), @r#"
    function user.f() -> bool throws never {
      { : true
        let g = : () -> int throws never
          () -> int { ... } : () -> int throws never
            {
              return "wrong"
            }
        true : true
      }
      !! 52..59: type mismatch: expected int, got "wrong"
    }
    lambda user.f {
    }
    "#);
}

#[test]
fn void_function_return_value_error() {
    let mut db = make_db();
    let file = db.file("test.baml", "function f() -> void { return 42; }");
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.f() -> null throws never {
      { : never
        return 42 : 42
      }
      !! 30..32: type mismatch: expected null, got 42
    }
    ");
}

#[test]
fn void_function_result_is_the_unit_value() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function g() -> void { }
function f() -> int { let x = g(); 1 }
"#,
    );
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.g() -> null throws never {
      { : null
      }
    }
    function user.f() -> int throws never {
      { : 1
        let x = g() : null
        1 : 1
      }
    }
    ");
}

#[test]
fn void_function_bare_call_ok() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function g() -> void { }
function f() -> int { g(); 1 }
"#,
    );
    insta::assert_snapshot!(render_tir(&db, file), @"
    function user.g() -> null throws never {
      { : null
      }
    }
    function user.f() -> int throws never {
      { : 1
        g() : null
        1 : 1
      }
    }
    ");
}

#[test]
fn lambda_checks_against_aliased_and_optional_function_contexts() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
type Body = () -> void throws never

function takes_direct(cb: Body) -> void {
    cb()
}

function takes_optional(cb: Body?) -> void {
    cb?.()
}

function main() -> void {
    takes_direct(() -> { assert.is_true(true); })
    takes_optional(() -> { assert.is_true(true); })
}
"#,
    );

    let tir = render_tir(&db, file);
    assert!(
        !tir.contains("type mismatch"),
        "expected lambda alias checking without mismatches, got:\n{tir}"
    );
    assert!(
        tir.contains("() -> { ... } : () -> null throws never"),
        "expected lambdas to inherit unit-returning aliased function context, got:\n{tir}"
    );
}

#[test]
fn explicit_unknown_list_annotation_pins_element_type() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function main() -> int {
  let xs: unknown[] = []
  let r = ai.Role { name: "x", metadata: {} }
  xs.push(r)
  xs.push("hello")
  return 0
}
"#,
    );
    let output = render_tir(&db, file);
    assert!(
        !output.contains("type mismatch"),
        "heterogeneous pushes into `unknown[]` should type-check, got:\n{output}"
    );
    assert!(
        !output.contains("(evolving)"),
        "explicit `unknown[]` annotation should pin the element type, not evolve, got:\n{output}"
    );
}
