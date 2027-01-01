//! Phase 8 tests: catch/throw/throws + match parity in compiler2 TIR.

// Native exceptions, lambdas, and defer suites cover successful panic
// field access, inferred throwing lambdas, and throwing defer bodies.
use super::support::{make_db, tir_of};
use crate::engine::TestDbExt;

#[test]
fn chained_catches_render_each_handlers_typed_body() {
    let output = tir_of(
        r#"
function fail() -> int throws string {
    throw "original"
}

function recover() -> int throws never {
    fail() catch (first) {
        string => {
            own original = first;
            throw 42
        },
    } catch_all (second) {
        int => {
            own replacement = second;
            replacement
        },
    }
}
"#,
    );
    assert!(
        output.contains("own original = first : string"),
        "inner handler's typed block is missing:\n{output}"
    );
    assert!(
        output.contains("own replacement = second : 42"),
        "outer handler's typed block is missing:\n{output}"
    );
}

fn assert_declared_throws_violation(output: &str, declared: &str, thrown: &str, message: &str) {
    let expected =
        format!("declared throws is `{declared}`, but this function may also throw `{thrown}`");
    assert!(output.contains(&expected), "{message}, got:\n{output}");
}

#[test]
fn throw_expr_is_never_and_marks_following_code_dead() {
    let output = tir_of(
        r#"function f() -> int {
  own x = throw "boom"
  return 1
}"#,
    );
    assert!(
        output.contains(r#"own x = throw "boom" : never"#),
        "expected throw expression to infer as never, got:\n{output}"
    );
    assert!(
        output.contains("unreachable code"),
        "expected dead-code diagnostic after throw, got:\n{output}"
    );
}

#[test]
fn throw_call_catch_binds_catch_to_call_payload() {
    let output = tir_of(
        r#"class TimeoutError {
  retryAfterMs: int
}

function make_err() -> int {
  throw TimeoutError { retryAfterMs: 25 }
}

function f() -> int {
  return throw make_err() catch (e) {
    TimeoutError => e.retryAfterMs
  }
}"#,
    );
    assert!(
        output.contains("catch (throw make_err() : never)"),
        "expected parser/lowering shape for `throw f() catch (...)`, got:\n{output}"
    );
    assert!(
        output.contains("TimeoutError =>") && output.contains("e.retryAfterMs : int"),
        "expected catch arm rendering for payload catch, got:\n{output}"
    );
}

#[test]
fn throws_never_contract_violation_reports_error() {
    let output = tir_of(
        r#"function explode() -> int {
  throw "boom"
}

function f() -> int throws never {
  return explode()
}"#,
    );
    assert_declared_throws_violation(
        &output,
        "never",
        "string",
        "expected escaping throw type to include string",
    );
}

#[test]
fn scope_throws_what_its_tasks_throw() {
    let source = |throws: &str, body: &str| {
        format!(
            r#"function explode() -> int throws string {{
  throw "boom"
}}

function f() -> int throws {throws} {{
  {body}
}}"#
        )
    };
    for body in [
        "scope { spawn { explode() }; 1 }",
        "scope { if (true) { spawn { explode() }; } 1 }",
        // The types do not say that the `await` always runs.
        "scope { own job = spawn { explode() }; (await job) catch (e) { string => 2 } }",
    ] {
        assert_declared_throws_violation(
            &tir_of(&source("never", body)),
            "never",
            "string",
            "expected the scope to throw its task's error",
        );
        let declared = tir_of(&source("string", body));
        assert!(
            !declared.contains("!!") && !declared.contains("extraneous"),
            "`{body}` throws string, got:\n{declared}"
        );
        let caught = format!("({body}) catch (e) {{ string => 3 }}");
        let caught = tir_of(&source("never", &caught));
        assert!(
            !caught.contains("!!"),
            "`{body}` can be caught, got:\n{caught}"
        );
    }
    // A task that is not the scope's throws nothing there.
    let outside = tir_of(&source(
        "never",
        "scope { own go = () -> { spawn { explode() } }; go(); 1 }",
    ));
    assert!(!outside.contains("!!"), "got:\n{outside}");
}

#[test]
fn extraneous_throws_declaration_is_warning() {
    let output = tir_of(
        r#"function f() -> int throws string {
  return 1
}"#,
    );
    assert!(
        output.contains("??"),
        "expected warning marker for extraneous throws declaration, got:\n{output}"
    );
    assert!(
        output.contains("extraneous throws declaration"),
        "expected extraneous throws diagnostic, got:\n{output}"
    );
}

#[test]
fn open_throws_contract_keeps_other_extraneous_members_as_warning() {
    let output = tir_of(
        r#"class UnusedError {}

function f(value: unknown) -> int throws unknown | UnusedError {
  throw value
}"#,
    );
    assert!(
        output.contains("??") && output.contains("extraneous throws declaration: UnusedError"),
        "expected the unused concrete member to remain a warning, got:\n{output}"
    );
}

#[test]
fn interface_default_method_throws_contract_does_not_warn_e0097() {
    let output = tir_of(
        r#"interface Visitor {
  type Error
  function on_node(self, x: int) -> null throws Self.Error {
    null
  }
}"#,
    );
    assert!(
        !output.contains("extraneous throws declaration"),
        "interface default methods declare a throws contract for implementors and must not emit E0097, got:\n{output}"
    );
}

#[test]
fn match_bare_type_arm_narrows_scrutinee_in_arm_scope() {
    let output = tir_of(
        r#"class Ok {
  value: int
}

class Err {
  message: string
}

function f(r: Ok | Err) -> int {
  return match (r) {
    Ok => r.value
    _ => 0
  }
}"#,
    );
    assert!(
        output.contains("Ok =>"),
        "expected bare-type arm to parse as type-pattern arm, got:\n{output}"
    );
    assert!(
        output.contains("r.value : int"),
        "expected scrutinee narrowing in Ok arm, got:\n{output}"
    );
}

#[test]
fn bare_type_match_arm_is_not_variable_binding() {
    let output = tir_of(
        r#"class TimeoutError {
  retryAfterMs: int
}

class OtherError {
  code: int
}

function f(e: TimeoutError | OtherError) -> int {
  return match (e) {
    TimeoutError => e.retryAfterMs
    _ => 0
  }
}"#,
    );
    assert!(
        !output.contains("unresolved name: `TimeoutError"),
        "bare type arm should not be treated as a value binding, got:\n{output}"
    );
    assert!(
        output.contains("e.retryAfterMs : int"),
        "expected narrowing from bare-type sugar, got:\n{output}"
    );
}

#[test]
fn impossible_typed_match_binding_reports_mismatch() {
    let output = tir_of(
        r#"function f(x: int) -> string {
  return match (x) {
    own s: string => s,
    _ => "fallback"
  }
}"#,
    );
    assert!(
        output.contains("expected `int`, found `string`"),
        "expected `own s: string` against int scrutinee to report a type mismatch, got:\n{output}"
    );
    assert!(
        output.contains("s: string =>"),
        "expected diagnostic output to include the impossible string arm, got:\n{output}"
    );
    assert!(
        !output.contains("unreachable arm"),
        "invalid typed patterns should not emit secondary reachability diagnostics, got:\n{output}"
    );
}

#[test]
fn impossible_array_chain_match_arm_is_unreachable() {
    let output = tir_of(
        r#"function f(xs: int[]) -> string {
  return match (xs) {
    []: string[] => "bad",
    _ => "fallback"
  }
}"#,
    );
    assert!(
        output.contains("`, found `"),
        "expected `[]: string[]` against int[] scrutinee to produce a type mismatch, got:\n{output}"
    );
    assert!(
        output.contains("string[]"),
        "expected type-mismatch diagnostic to mention string[], got:\n{output}"
    );
}

#[test]
fn array_pattern_with_non_array_ascription_is_rejected() {
    let output = tir_of(
        r#"function f(xs: int[]) -> string {
  return match (xs) {
    []: int => "bad",
    _ => "fallback"
  }
}"#,
    );
    assert!(
        output.contains("`, found `"),
        "expected `[]: int` against int[] scrutinee to produce a type mismatch, got:\n{output}"
    );
}

#[test]
fn typed_pattern_without_widening_does_not_make_union_match_exhaustive() {
    let output = tir_of(
        r#"function f(v: int | string) -> string {
  return match (v) {
    own x: int => "int"
  }
}"#,
    );
    assert!(
        output.contains("non-exhaustive match"),
        "expected plain int arm to leave string branch uncovered, got:\n{output}"
    );
    assert!(
        output.contains("missing:"),
        "expected non-exhaustive diagnostic to include missing case details, got:\n{output}"
    );
}

#[test]
fn catch_binding_is_narrowed_per_arm() {
    let output = tir_of(
        r#"class TimeoutError {
  retryAfterMs: int
}

class OtherError {
  code: int
}

function fail(which: int) -> int {
  if (which == 0) {
    throw TimeoutError { retryAfterMs: 5 }
  }
  throw OtherError { code: 9 }
}

function f(which: int) -> int {
  return fail(which) catch (e) {
    TimeoutError => e.retryAfterMs
    _ => 0
  }
}"#,
    );
    assert!(
        output.contains("TimeoutError =>"),
        "expected typed catch arm to lower correctly, got:\n{output}"
    );
    assert!(
        output.contains("e.retryAfterMs : int"),
        "expected per-arm catch-binding narrowing, got:\n{output}"
    );
}

#[test]
fn unreachable_catch_arm_is_warning() {
    let output = tir_of(
        r#"class TimeoutError {
  retryAfterMs: int
}

function fail() -> int {
  throw TimeoutError { retryAfterMs: 5 }
}

function f() -> int {
  return fail() catch (e) {
    _ => 1
    TimeoutError => 2
  }
}"#,
    );
    assert!(
        output.contains("??") && output.contains("unreachable arm"),
        "expected unreachable catch arm warning, got:\n{output}"
    );
}

#[test]
fn mixed_panic_union_catch_binding_requires_further_narrowing() {
    let output = tir_of(
        r#"class AppError {
  code: int
}

function fail(which: int) -> int {
  if (which == 0) {
    throw AppError { code: 7 }
  }
  1 / 0
}

function f(which: int) -> int {
  return fail(which) catch (e) {
    AppError | baml.panics.DivisionByZero => e.code
    _ => 0
  }
}"#,
    );
    // Multi-variant union bindings require instanceof narrowing before field
    // access, so `e.code` should produce a "has no member" error.
    assert!(
        output.contains("has no member"),
        "mixed union catch bindings should require further narrowing before field access, got:\n{output}"
    );
}

#[test]
fn function_type_throws_direct_callback_violation_is_humanized() {
    let output = tir_of(
        r#"function forward(cb: (value: int) -> int) -> int throws never {
  return cb(1)
}"#,
    );
    assert!(
        output
            .contains("this body may throw through callback `cb`, but declared throws is `never`."),
        "expected direct callback violation to mention the callback explicitly, got:\n{output}"
    );
    assert!(
        output.contains(
            "The callback type does not say what it can throw. If `cb` is an infallible host callback, annotate it with `throws never`; otherwise catch the call or let the enclosing function declare/propagate the callback's throws."
        ),
        "expected direct callback violation to frame `throws never` as the infallible-host-callback case, got:\n{output}"
    );
}

#[test]
fn omitted_lambda_throws_inherits_direct_callback_context() {
    let output = tir_of(
        r#"function forward(cb: (value: int) -> int) -> int {
  return cb(1)
}

function f() -> int throws never {
  return forward((value: int) -> int {
    throw "boom"
  })
}"#,
    );
    // The inline lambda's effective throws (`string`) binds the callee's
    // effect param, so the checker reports the precise violation — not the
    // older "may throw through callback" fallback that couldn't name the type.
    assert_declared_throws_violation(
        &output,
        "never",
        "string",
        "expected omitted inline lambda throws to propagate through the callback param",
    );
}

#[test]
fn explicit_lambda_throws_annotation_is_checked_against_body() {
    let output = tir_of(
        r#"function f() -> int {
  own risky = (x: int) -> int throws never {
    throw "boom"
  }
  return risky(1)
}"#,
    );
    assert_declared_throws_violation(
        &output,
        "never",
        "string",
        "expected explicit lambda throws annotation to report the concrete escaping throw",
    );
}

#[test]
fn function_type_throws_local_alias_wrapper_uses_typed_callee_surface() {
    let output = tir_of(
        r#"function outer(cb: (value: int) -> int) -> int {
  return cb(1)
}

function f(cb: (value: int) -> int) -> int throws never {
  own h = outer
  return h(cb)
}"#,
    );
    assert!(
        output
            .contains("this body may throw through callback `cb`, but declared throws is `never`."),
        "expected typed call through local wrapper alias to propagate callback throws with callback-aware wording, got:\n{output}"
    );
    assert!(
        !output.contains("missing unknown"),
        "expected typed call path to avoid collapsing wrapper propagation to unknown, got:\n{output}"
    );
}

#[test]
fn omitted_lambda_throws_inherits_optional_function_context() {
    let output = tir_of(
        r#"function maybe_call(cb: ((value: int) -> int throws string)?) -> int {
  return cb?.(1) ?? 0
}

function f() -> int throws never {
  return maybe_call((value: int) -> int {
    throw "boom"
  })
}"#,
    );
    assert_declared_throws_violation(
        &output,
        "never",
        "string",
        "expected omitted inline lambda to inherit optional function throws context",
    );
}

#[test]
fn function_type_throws_optional_call_propagates_callback_surface() {
    let output = tir_of(
        r#"function f(cb: ((value: int) -> int throws string)?) -> int throws never {
  return cb?.(1) ?? 0
}"#,
    );
    assert_declared_throws_violation(
        &output,
        "never",
        "string",
        "expected optional call to propagate the callee throws surface into the contract check",
    );
}

#[test]
fn named_reordered_callback_arg_instantiates_throws_from_call_plan() {
    let output = tir_of(
        r#"function invoke(cb: (value: int) -> int, value: int = 1) -> int {
  cb(value)
}

function risky(value: int) -> int throws string {
  throw "boom"
}

function f() -> int throws never {
  invoke(value = 1, cb = risky)
}"#,
    );
    assert_declared_throws_violation(
        &output,
        "never",
        "string",
        "expected reordered named callback arg to instantiate concrete throws",
    );
}

#[test]
fn callable_throws_uses_call_plan_for_named_reordered_args() {
    let output = tir_of(
        r#"function invoke(cb: (value: int) -> int, value: int = 1) -> int {
  cb(value)
}

function forward(cb: (value: int) -> int) -> int {
  invoke(value = 1, cb = cb)
}

function risky(value: int) -> int throws string {
  throw "boom"
}

function f() -> int throws never {
  forward(risky)
}"#,
    );
    assert_declared_throws_violation(
        &output,
        "never",
        "string",
        "expected callable throws summary to use reordered named call binding",
    );
}

#[test]
fn unbound_method_call_propagates_callback_surface() {
    let output = tir_of(
        r#"class Box {
  function call<E>(self, cb: () -> int throws E) -> int throws E {
    return cb()
  }
}

function risky() -> int throws string {
  throw "boom"
}

function f(box: Box) -> int throws never {
  return Box.call(box, risky)
}"#,
    );
    assert_declared_throws_violation(
        &output,
        "never",
        "string",
        "expected unbound method call to report the concrete escaping throw",
    );
    assert!(
        !output.contains("missing unknown"),
        "expected unbound method call to avoid collapsing the propagated throw to unknown, got:\n{output}"
    );
}

#[test]
fn omitted_lambda_throws_inherits_builtin_map_callback_context() {
    let output = tir_of(
        r#"function f(values: int[]) -> int[] throws never {
  return values.map((value: int) -> int {
    throw "boom"
  })
}"#,
    );
    // The lambda's EFFECTIVE throws (`string`, from its body) feeds `map`'s
    // throws generic, so the violation names the concrete type rather than a
    // symbolic `E` or a collapsed `unknown`.
    assert_declared_throws_violation(
        &output,
        "never",
        "string",
        "expected builtin map to propagate omitted inline lambda throws",
    );
    assert!(
        !output.contains("missing unknown"),
        "expected builtin map omitted lambda path to stay concrete rather than collapsing to unknown, got:\n{output}"
    );
}

#[test]
fn function_type_throws_builtin_map_propagates_callback_surface() {
    let output = tir_of(
        r#"function f(values: int[]) -> int[] throws never {
  return values.map((value: int) -> int throws string {
    throw "boom"
  })
}"#,
    );
    assert_declared_throws_violation(
        &output,
        "never",
        "string",
        "expected builtin map to propagate callback throws into the enclosing contract check",
    );
}

#[test]
fn defining_a_throwing_lambda_does_not_charge_the_enclosing_functions_throw_set() {
    let output = tir_of(
        r#"function defines(value: int) -> int throws never {
  own risky = (n: int) -> int {
    throw "boom"
  }
  return value
}

function calls(value: int) -> int throws never {
  return defines(value)
}"#,
    );
    // `defines` never invokes `risky`, so `boom` is the lambda's effect and not
    // its definer's. The distinction is carried by walking the body structurally
    // and stopping at `Expr::Lambda`; a flat scan of the expression arena would
    // see the `throw` as though `defines` wrote it, give `defines` a
    // package-level throw set of `string`, and propagate that to every caller.
    assert!(
        !output.contains("declared throws"),
        "neither the definer nor its caller may violate `throws never`, got:\n{output}"
    );
    assert!(
        output.contains("(n: int) -> int throws \"boom\""),
        "the throw must land on the lambda's inferred type, got:\n{output}"
    );
}

#[test]
fn alias_hidden_omitted_lambda_reports_local_violation() {
    let output = tir_of(
        r#"type HiddenHandler = (value: int) -> int throws never

function store(handler: HiddenHandler) -> int throws never {
  return handler(1)
}

function f() -> int {
  return store((value: int) -> int {
    throw "boom"
  })
}"#,
    );
    assert_declared_throws_violation(
        &output,
        "never",
        "string",
        "expected alias-hidden local violation to report the escaping throw",
    );
}

#[test]
fn returned_omitted_lambda_reports_local_violation() {
    let output = tir_of(
        r#"function make() -> (value: int) -> int {
  return (value: int) -> int {
    throw "boom"
  }
}"#,
    );
    assert_declared_throws_violation(
        &output,
        "never",
        "string",
        "expected returned omitted lambda violation to report the escaping throw",
    );
}

#[test]
fn function_type_throws_alias_hidden_callback_rejects_throwing_value() {
    let output = tir_of(
        r#"type HiddenHandler = (value: int) -> int throws never

function store(handler: HiddenHandler) -> int throws never {
  return handler(1)
}

function risky(value: int) -> int throws string {
  throw "boom"
}

function f() -> int {
  return store(risky)
}"#,
    );
    assert!(
        output.contains("`, found `")
            && output.contains("HiddenHandler")
            && output.contains("throws string"),
        "expected alias-hidden callback surface to stay explicit-only, got:\n{output}"
    );
}

#[test]
fn function_type_throws_stored_callback_rejects_throwing_value() {
    let output = tir_of(
        r#"class Holder {
  cb: (value: int) -> int
}

function risky(value: int) -> int throws string {
  throw "boom"
}

function store() -> Holder {
  return Holder { cb: risky }
}"#,
    );
    assert!(
        output.contains("`, found `")
            && output.contains("(value: int) -> int")
            && output.contains("throws string"),
        "expected stored callback surfaces to stay explicit-only, got:\n{output}"
    );
}

#[test]
fn function_type_throws_returned_closure_rejects_throwing_value() {
    let output = tir_of(
        r#"function make() -> (value: int) -> int {
  own risky = (value: int) -> int throws string {
    throw "boom"
  }
  return risky
}"#,
    );
    assert!(
        output.contains("`, found `")
            && output.contains("(value: int) -> int")
            && output.contains("throws string"),
        "expected returned closure surface to stay explicit-only, got:\n{output}"
    );
}

#[test]
fn literal_catch_arm_does_not_consume_entire_type_from_residual() {
    let output = tir_of(
        r#"function fail() -> int {
  throw 42
}

function f() -> int {
  return fail() catch (e) {
    42 => 1,
    int => 2,
    _ => 3
  }
}"#,
    );
    let unreachable_count = output.matches("unreachable arm").count();
    assert_eq!(
        unreachable_count, 2,
        "under literal-grain facts the typed and wildcard arms are dead, got:
{output}"
    );
}

#[test]
fn enum_variant_catch_arm_does_not_consume_entire_enum_from_residual() {
    let output = tir_of(
        r#"enum Status {
  Active
  Inactive
  Pending
}

function fail(which: int) -> int {
  if (which == 0) { throw Status.Active }
  if (which == 1) { throw Status.Inactive }
  throw Status.Pending
}

function f() -> int {
  return fail(0) catch (e) {
    Status.Active => 1,
    Status => 2,
    _ => 3
  }
}"#,
    );
    let unreachable_count = output.matches("unreachable arm").count();
    assert!(
        unreachable_count <= 1,
        "typed Status arm after Status.Active arm should NOT be unreachable, got:\n{output}"
    );
}

#[test]
fn spawn_with_modifier_typechecks() {
    let output = tir_of(
        r#"function f() -> int {
  own limit = baml.sync.Semaphore.new(2) catch (e) { baml.errors.InvalidArgument => baml.sys.panic("positive") };
  own x = spawn with limit { 1 };
  await x
}"#,
    );
    // `!!` marks a diagnostic; `!error` is only an error-TYPED expression, so
    // checking for it alone passes a mismatch that leaves the types intact.
    assert!(
        !output.contains("!!"),
        "a Limit modifier must typecheck cleanly, got:\n{output}"
    );
    assert!(
        output.contains(".with(limit)) : baml.future.Future<int, never>"),
        "a Limit leaves the task's value and error types alone, got:\n{output}"
    );
}

#[test]
fn spawn_with_type_changing_modifier_carries_its_output() {
    let output = tir_of(
        r#"class Stringify {}
implements<T, E> baml.spawn.Modifier<T, E> for Stringify {
  type Output = string
  function apply(self, plan: baml.spawn.Plan<T, E>) -> baml.spawn.Plan<string, E> throws never {
    plan.wrap((body: () -> T throws E) -> string throws E { own _ = body(); "wrapped" })
  }
}
function f() -> string {
  own s = Stringify {};
  own x = spawn with s { 1 };
  await x
}"#,
    );
    assert!(
        !output.contains("!!"),
        "a type-changing modifier must typecheck cleanly, got:\n{output}"
    );
    assert!(
        output.contains(".with(s)) : baml.future.Future<string, never>"),
        "a modifier's `Output` must reach the future's value type, got:\n{output}"
    );
}

#[test]
fn spawn_with_apply_error_joins_the_spawner_throws() {
    let output = tir_of(
        r#"class Refuses {}
implements<T, E> baml.spawn.Modifier<T, E> for Refuses {
  type ApplyError = string
  function apply(self, plan: baml.spawn.Plan<T, E>) -> baml.spawn.Plan<T, E> throws string {
    throw "refused"
  }
}
function f() -> int throws never {
  own r = Refuses {};
  own x = spawn with r { 1 };
  await x
}"#,
    );
    // `f` declares `throws never`, so the apply error surfacing in its throws
    // is exactly this diagnostic. (The fixture spells `string` itself, so its
    // mere presence in the output proves nothing.)
    assert!(
        output.contains("declared throws is `never`, but this function may also throw `string`"),
        "a modifier's `ApplyError` must reach the spawner's throws surface, got:\n{output}"
    );
    assert!(
        output.contains(".with(r)) : baml.future.Future<int, never>"),
        "`ApplyError` must not leak into the task's error type, got:\n{output}"
    );
}

#[test]
fn defer_return_escape_reports_error() {
    let output = tir_of(
        r#"function f() -> int {
  defer { return 1 }
  0
}"#,
    );
    assert!(
        output.contains("`return` cannot leave a `defer` body"),
        "expected DeferControlFlowEscape error for return, got:\n{output}"
    );
}

#[test]
fn defer_break_escape_reports_error() {
    let output = tir_of(
        r#"function f() -> int {
  for (own i in [1, 2]) {
    defer { break }
  }
  0
}"#,
    );
    assert!(
        output.contains("`break` cannot leave a `defer` body"),
        "expected DeferControlFlowEscape error for break escaping to the outer loop, got:\n{output}"
    );
}

#[test]
fn captured_scrutinee_in_int_literal_or_pattern_is_not_narrowed() {
    let output = tir_of(
        r#"function f() -> 92 | 34 | 10 {
  own b = 10;
  own updater = (x: int) -> { b = x };
  match (b) {
    92 | 34 | 10 => b,
    _ => 10
  }
}"#,
    );
    assert!(
        output.contains("expected `10 | 34 | 92`, found `int`"),
        "captured local `b` must not be narrowed by match arms without rebinding, got:\n{output}"
    );
}

#[test]
fn interface_default_method_throws_generic_alias_panic_is_rejected_with_e0165() {
    let output = tir_of(
        r#"type Id<T> = T
type Wrapped<T> = T | MyErr

class MyPanic {
  msg: string
  implements baml.panics.Panic {}
}

class MyErr {
  msg: string
}

interface I {
  function bad_direct(self) -> void throws Id<MyPanic> {}
  function bad_union(self) -> void throws MyErr | Id<MyPanic> {}
  function bad_nested(self) -> void throws Wrapped<Wrapped<MyPanic>> {}
  function good_err(self) -> void throws Id<MyErr> {}
  function good_nested(self) -> void throws Wrapped<Wrapped<MyErr>> {}
}"#,
    );
    let panic_count = output
        .matches("extraneous throws declaration: MyPanic")
        .count();
    assert_eq!(
        panic_count, 3,
        "expected panic-in-throws rejection for `bad_direct`, `bad_union`, and `bad_nested` (and NOT `good_err` / `good_nested`), got:\n{output}"
    );
    assert!(
        !output.contains("extraneous throws declaration: MyErr"),
        "non-panic `Id<MyErr>` and `Wrapped<Wrapped<MyErr>>` must be accepted, got:\n{output}"
    );
}

#[test]
fn interface_default_method_throws_deep_alias_chain_beyond_64_is_rejected() {
    use std::fmt::Write as _;

    let mut src = String::from(
        "class MyPanic {\n  msg: string\n  implements baml.panics.Panic {}\n}\n\
         class MyErr {\n  msg: string\n}\n\
         type A0 = MyPanic\n",
    );
    for i in 1..=65 {
        let _ = writeln!(src, "type A{i} = A{}", i - 1);
    }
    src.push_str("type Wrap<T> = T | MyErr\n");
    let mut nested = String::from("MyPanic");
    for _ in 0..65 {
        nested = format!("Wrap<{nested}>");
    }
    let _ = writeln!(
        src,
        "interface I {{\n  function bad_plain(self) -> void throws A65 {{}}\n  function bad_generic(self) -> void throws {nested} {{}}\n}}"
    );

    let output = tir_of(&src);
    let panic_count = output
        .matches("extraneous throws declaration: MyPanic")
        .count();
    assert_eq!(
        panic_count, 2,
        "expected panic-in-throws rejection across 65-deep plain and generic alias chains, got:\n{output}"
    );
}

#[test]
fn interface_default_method_throws_many_sibling_aliases_detects_panic() {
    use std::fmt::Write as _;

    let mut src = String::from(
        "class MyPanic {\n  msg: string\n  implements baml.panics.Panic {}\n}\n\
         type Id<T> = T\n",
    );
    let mut dup_union = String::new();
    for _ in 0..600 {
        dup_union.push_str("Id<int> | ");
    }
    dup_union.push_str("Id<MyPanic>");

    let mut distinct_union = String::new();
    for i in 0..550 {
        let _ = write!(distinct_union, "Id<{i}> | ");
    }
    distinct_union.push_str("Id<MyPanic>");

    let _ = writeln!(
        src,
        "interface I {{\n  function bad_dups(self) -> void throws {dup_union} {{}}\n  function bad_distinct(self) -> void throws {distinct_union} {{}}\n}}"
    );

    let output = tir_of(&src);
    let panic_count = output
        .matches("extraneous throws declaration: MyPanic")
        .count();
    assert_eq!(
        panic_count, 2,
        "expected panic-in-throws rejection after 550+ sibling duplicate/distinct generic aliases, got:\n{output}"
    );
}

#[test]
fn interface_default_method_throws_exponential_acyclic_alias_dag_is_fast_and_exact() {
    use std::fmt::Write as _;

    let mut src = String::from(
        "class MyPanic {\n  msg: string\n  implements baml.panics.Panic {}\n}\n\
         class GenericPanic<T> {\n  val: T\n  implements baml.panics.Panic {}\n}\n\
         class L<T> {}\n\
         class R<T> {}\n\
         type A0<T> = int\n\
         type P0<T> = MyPanic\n\
         type Gp<T> = GenericPanic<T>\n",
    );
    for i in 1..=24 {
        let _ = writeln!(src, "type A{i}<T> = A{}<L<T>> | A{}<R<T>>", i - 1, i - 1);
        let _ = writeln!(src, "type P{i}<T> = P{}<L<T>> | P{}<R<T>>", i - 1, i - 1);
    }
    src.push_str(
        "interface I {\n\
           function ok_dag(self) -> void throws A24<int> {}\n\
           function bad_dag(self) -> void throws P24<int> {}\n\
           function bad_generic_panic(self) -> void throws Gp<int> {}\n\
         }\n",
    );

    let output = tir_of(&src);
    assert_eq!(
        output
            .matches("extraneous throws declaration: MyPanic")
            .count(),
        1,
        "expected MyPanic diagnostic for P24<int> and none for A24<int>, got:\n{output}"
    );
    assert_eq!(
        output
            .matches("extraneous throws declaration: GenericPanic<int>")
            .count(),
        1,
        "expected GenericPanic<int> diagnostic for Gp<int>, got:\n{output}"
    );
}

#[test]
fn interface_default_method_throws_capped_alias_reports_truncation_and_nested_siblings_work() {
    use std::fmt::Write as _;

    let mut src = String::from(
        "class MyPanic {\n  msg: string\n  implements baml.panics.Panic {}\n}\n\
         type Id<T> = T\n",
    );
    for i in 0..35 {
        let _ = writeln!(
            src,
            "class P{i} {{\n  msg: string\n  implements baml.panics.Panic {{}}\n}}"
        );
    }
    src.push_str("type HugePanics = ");
    for i in 0..35 {
        if i > 0 {
            src.push_str(" | ");
        }
        let _ = write!(src, "P{i}");
    }
    src.push('\n');

    let mut nested_siblings = String::new();
    for i in 0..520 {
        let _ = write!(nested_siblings, "Id<Id<{i}>> | ");
    }
    nested_siblings.push_str("Id<Id<MyPanic>>");

    let _ = writeln!(
        src,
        "interface I {{\n  function bad_capped(self) -> void throws HugePanics {{}}\n  function bad_nested_siblings(self) -> void throws {nested_siblings} {{}}\n}}"
    );

    let output = tir_of(&src);
    let mut capped_diag = None;
    let mut nested_diag = None;
    let mut current_fn = "";
    for line in output.lines() {
        if line.starts_with("function user.I.bad_capped(") {
            current_fn = "bad_capped";
        } else if line.starts_with("function user.I.bad_nested_siblings(") {
            current_fn = "bad_nested_siblings";
        } else if line.contains("extraneous throws declaration:") {
            match current_fn {
                "bad_capped" => capped_diag = Some(line),
                "bad_nested_siblings" => nested_diag = Some(line),
                _ => {}
            }
        }
    }
    let capped_diag = capped_diag
        .unwrap_or_else(|| panic!("expected extraneous throws diag on bad_capped:\n{output}"));
    assert!(
        capped_diag.contains("... (additional panic types may be omitted)"),
        "expected truncation marker on bad_capped, got: {capped_diag}"
    );
    let nested_diag = nested_diag.unwrap_or_else(|| {
        panic!("expected extraneous throws diag on bad_nested_siblings:\n{output}")
    });
    assert!(
        nested_diag.ends_with("extraneous throws declaration: MyPanic"),
        "expected exact MyPanic without truncation marker on bad_nested_siblings, got: {nested_diag}"
    );
}

#[test]
fn interface_default_method_throws_oversized_witness_omits_unbound_template_param() {
    use std::fmt::Write as _;

    let mut src = String::from(
        "class GenericPanic<T> {\n  val: T\n  implements baml.panics.Panic {}\n}\n\
         class Pair<A, B> {\n  a: A\n  b: B\n}\n\
         type A0<T> = GenericPanic<T>\n",
    );
    for i in 1..=14 {
        let _ = writeln!(src, "type A{i}<T> = A{}<Pair<T, T>>", i - 1);
    }
    src.push_str(
        "interface I {\n\
           function bad_overflow_site(self) -> void throws A13<int[]> {}\n\
           function bad_overflow_composed(self) -> void throws A14<int[]> {}\n\
         }\n",
    );

    let output = tir_of(&src);
    let diag_lines: Vec<&str> = output
        .lines()
        .filter(|line| line.contains("extraneous throws declaration:"))
        .collect();
    assert_eq!(
        diag_lines.len(),
        2,
        "expected E0097 for both A13<int[]> and A14<int[]>, got:\n{output}"
    );
    for line in &diag_lines {
        assert!(
            line.contains("... (additional panic types may be omitted)"),
            "expected truncation marker in diagnostic line, got: {line}"
        );
        assert!(
            !line.contains("Pair<T, T>") && !line.contains("GenericPanic<"),
            "must not leak unbound template parameter `T` from failed substitution, got: {line}"
        );
    }
}

/// A recursive generic alias is refused where it is declared, and inferring
/// through it ends: unfolding one instantiation against another never would.
#[test]
fn inference_does_not_unfold_a_recursive_generic_alias() {
    let output = tir_of(
        r#"class Box<T> { v: T }
type Tree<T> = T | Tree<T>[]
type Callback<T> = () -> Callback<T> | T throws never

function leaf<T>(b: Box<Tree<T>>) -> T throws never { leaf(b) }
function of_tree(b: Box<Tree<int>>) -> int throws never { leaf(b) }

function last<T>(f: Callback<T>) -> T throws never { last(f) }
function of_callback(f: Callback<int>) -> int throws never { last(f) }"#,
    );
    let errors: Vec<&str> = output.lines().filter(|line| line.contains("!!")).collect();
    assert_eq!(errors.len(), 2, "got:\n{output}");
    assert!(
        errors
            .iter()
            .all(|line| line.contains("recursive type alias cycle")),
        "got:\n{output}"
    );
}

/// A template refuses a value that may be null, however its type is spelled.
#[test]
fn untagged_template_refuses_an_alias_of_a_nullable_type() {
    let output = tir_of(
        r#"type MaybeName = string?

function direct(name: string?) -> string { `hello ${name}` }

function aliased(name: MaybeName) -> string { `hello ${name}` }

function plain(name: string) -> string { `hello ${name}` }"#,
    );
    let refused: Vec<&str> = output
        .lines()
        .filter(|line| line.contains("it may be null"))
        .collect();
    assert_eq!(refused.len(), 2, "got:\n{output}");
    assert!(refused[0].contains("`string | null`"), "got:\n{output}");
    assert!(refused[1].contains("`MaybeName`"), "got:\n{output}");
}

/// A declared error is thrown when something narrower is: a variant of a
/// declared enum, a function the declared function type admits, an implementor
/// of a declared interface named through an alias.
#[test]
fn throwing_a_narrower_type_covers_the_declared_one() {
    let output = tir_of(
        r#"enum Color { Red Blue }
interface Failure {}
class Oops { implements Failure {} }
type Errors = Oops | string

function variant() -> int throws Color { throw Color.Red }

function make() -> int throws never { 1 }
function wider_function() -> int throws (() -> int | string throws never) { throw make }

function through_alias(e: Errors) -> int throws Failure | string { throw e }

function other_function() -> int throws (() -> bool throws never) | string { throw "s" }"#,
    );
    let warnings: Vec<&str> = output
        .lines()
        .filter(|line| line.contains("extraneous throws declaration:"))
        .collect();
    assert_eq!(warnings.len(), 1, "got:\n{output}");
    assert!(
        warnings[0].contains("() -> bool throws never"),
        "got:\n{output}"
    );
}

/// An error that may or may not be of the arm's type reaches the arm.
#[test]
fn catch_arm_for_an_undecided_fact_is_reachable() {
    let output = tir_of(
        r#"interface Tag {}
interface Other {}

function risky(o: Other) -> int throws Other { throw o }
function another_interface(o: Other) -> int throws Other {
  risky(o) catch (e) { Tag => 0 }
}
function callback(cb: () -> int) -> int {
  cb() catch (e) { string => 0 }
}"#,
    );
    assert!(!output.contains("unreachable arm"), "got:\n{output}");
}

/// A parameter default runs in the callee, so what it throws is part of what
/// the function throws: judged by a closed clause, and inferred without one.
#[test]
fn a_parameter_default_throws_from_its_function() {
    let throws = |declaration: &str, caller: &str| -> Vec<String> {
        let mut db = make_db();
        db.file(
            "test.baml",
            &format!(
                "class Boom {{ m: string }}\n\
                 function bad() -> int throws Boom {{ throw Boom {{ m: \"x\" }} }}\n\
                 {declaration}\n\
                 function caller() -> int throws never {{ {caller} }}\n"
            ),
        );
        baml_db::collect_compiler2_diagnostics(&db)
            .into_iter()
            .map(|diagnostic| diagnostic.message)
            .collect()
    };
    let may_throw = |thrown: &str| {
        vec![format!(
            "declared throws is `never`, but this function may also throw `{thrown}`"
        )]
    };

    for refused in [
        "function f(a: int = bad()) -> int throws never { a }",
        "class C { function f(self, a: int = bad()) -> int throws never { a } }",
    ] {
        assert_eq!(throws(refused, "0"), may_throw("Boom"), "{refused}");
    }
    for allowed in [
        "function f(a: int = bad()) -> int throws Boom { a }",
        "function f(a: int = bad() catch (e) { _ => 0 }) -> int throws never { a }",
    ] {
        assert_eq!(throws(allowed, "0"), [] as [String; 0], "{allowed}");
    }

    // The caller sees what an open clause infers.
    let inferred = "function f(a: int = bad()) -> int { a }";
    assert_eq!(throws(inferred, "f()"), may_throw("Boom"));
    let partial = "function f(a: int = bad()) -> int throws string | _ { a }";
    assert_eq!(throws(partial, "f()"), may_throw("string | Boom"));
    let generic = "function f<E>(g: () -> int throws E, a: int = g()) -> int throws E { a }";
    assert_eq!(
        throws(generic, "f(() -> int throws never { 1 })"),
        [] as [String; 0]
    );
    // A default that calls its own function settles.
    let recursive = "function f(a: int = f(a = 1)) -> int { if (a > 1) { throw \"big\" } a }";
    assert_eq!(throws(recursive, "f()"), may_throw("string"));
}

const LENDS_AND_THROWS: &str = r#"
class Err { at: int }
class Item { at: int }
function lent(own i: Item) -> Item lends { } throws Err {
  defer { throw Err { at: 1 }; }
  lend i
}
function number(mut n: int) -> int lends mut { mut n } throws Err {
  defer { throw Err { at: 1 }; }
  lend n
}
function maybe(mut n: int?) -> int? lends mut { mut n } throws Err {
  defer { throw Err { at: 1 }; }
  lend n
}
class Shelf {
  item: Item
  count: int
  function first(self) -> Item lends { self } throws Err {
    defer { throw Err { at: 1 }; }
    lend self.item
  }
  function total(self) -> int lends { self } throws Err {
    defer { throw Err { at: 1 }; }
    lend self.count
  }
}
function add(mut n: int) -> int { n += 1; n }
"#;

#[test]
fn a_catch_around_a_lending_call_is_too_early_for_the_end_of_the_loan() {
    for body in [
        "borrow x = lent(Item { at: 1 }) catch (e) { Err => { return 1; } }; x.at",
        "lent(Item { at: 1 }).at catch (e) { Err => 1 }",
        "own n = 1; borrow m = number(mut n) catch (e) { Err => { return 1; } }; m",
        "{ borrow x = lent(Item { at: 1 }); { drop x; } catch (e) { Err => {} }; 2 }",
        "own n: int? = 1; borrow m = (maybe(mut n) ?? 4) catch (e) { Err => { return 1; } }; m",
        "own n = 1; add(mut number(mut n)) catch (e) { Err => 1 }",
        "own s: Shelf? = null; borrow x = { s?.first() } catch (e) { Err => { return 1; } }; 2",
        "own s: Shelf? = null; borrow x = s?.total() catch (e) { Err => { return 1; } }; 2",
    ] {
        let output = tir_of(&format!(
            "{LENDS_AND_THROWS}function f() -> int throws never {{ {body} }}"
        ));
        assert_declared_throws_violation(&output, "never", "Err", body);
    }
}

#[test]
fn a_catch_around_all_of_a_loan_gets_its_errors() {
    for body in [
        "{ borrow x = lent(Item { at: 1 }); x.at } catch (e) { Err => 1 }",
        "{ borrow x = lent(Item { at: 1 }); drop x; 2 } catch (e) { Err => 1 }",
        "{ lent(Item { at: 1 }).at } catch (e) { Err => 1 }",
        "own n = 1; own m = number(mut n) catch (e) { Err => 1 }; m",
        "own n: int? = 1; own m = (maybe(mut n) ?? 4) catch (e) { Err => 1 }; m",
        "{ own n = 1; add(mut number(mut n)) } catch (e) { Err => 1 }",
    ] {
        let output = tir_of(&format!(
            "{LENDS_AND_THROWS}function f() -> int throws never {{ {body} }}"
        ));
        assert!(
            !output.contains("declared throws is `never`"),
            "{body}\n{output}"
        );
    }
}

#[test]
fn what_an_optional_chain_lends_never_gets_its_null() {
    let output =
        tir_of("function f(m: baml.Mutex<int>?) -> void { borrow mut x = m?.lock(); x = null; }");
    assert!(
        output.contains("its type must be exactly `int | null`; it is `int`"),
        "{output}"
    );
}
