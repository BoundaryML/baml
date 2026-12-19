use super::support::{make_db, render_tir};
use crate::engine::TestDbExt;

const REST_BINDING_ONLY: &str = "rest pattern `..` can only carry a binding";

const OLD_GATE: &str = "rest pattern `..` cannot carry a sub-pattern";

#[test]
fn rest_binding_types_slice_as_element_list() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f(xs: int[]) -> int {
    match (xs) {
        [let a, ..let r] => r[0],
        _ => 0
    }
}
"#,
    );
    let output = render_tir(&db, file);

    assert!(
        !output.contains(REST_BINDING_ONLY) && !output.contains(OLD_GATE),
        "rest binding should be allowed, got:\n{output}"
    );
    assert!(
        output.contains("r[0] : int"),
        "rest binding should be typed int[], so r[0] is int, got:\n{output}"
    );
}

#[test]
fn rest_binding_narrowing_ascription_is_rejected() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f(xs: (int | string)[]) -> int {
    match (xs) {
        [..let r: int[]] => r.length(),
        _ => 0
    }
}
"#,
    );
    let output = render_tir(&db, file);

    assert!(
        output.contains("type mismatch"),
        "narrowing the rest slice is statically dead; must be diagnosed, got:\n{output}"
    );
}

#[test]
fn rest_binding_ascription_must_take_every_instantiation() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f<T>(xs: T[]) -> int {
    match (xs) {
        [..let r: int[]] => r.length(),
    }
}
"#,
    );
    let output = render_tir(&db, file);
    assert!(
        output.contains("expected T[], got int[]"),
        "an ascription that only some `T[]` satisfy must be rejected, got:\n{output}"
    );
}

#[test]
fn or_pattern_rest_binding_missing_in_sibling_is_rejected() {
    let db = baml_db::testing::setup_test_db(
        r#"
function f(xs: int[]) -> int {
    match (xs) {
        [..let a] | [.._] => 1
    }
}

function main() -> int { 0 }
"#,
    );
    let diags = baml_db::collect_diagnostics(&db);

    assert!(
        diags
            .iter()
            .any(|d| d.message.contains("must bind the same names")),
        "one branch binds `a`, the other binds nothing, got: {:?}",
        diags.iter().map(|d| &d.message).collect::<Vec<_>>()
    );
}

#[test]
fn rest_binding_with_prefix_is_refutable_in_let() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f(xs: int[]) -> int {
    let [let a, ..let r] = xs
    return a
}
"#,
    );
    let output = render_tir(&db, file);

    assert!(
        output.contains("refutable pattern in"),
        "prefix requires length >= 1, so the let is refutable, got:\n{output}"
    );
}

#[test]
fn rest_bare_type_pattern_is_rejected() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f(xs: int[]) -> int {
    match (xs) {
        [let a, ..int] => a,
        _ => 0
    }
}
"#,
    );
    let output = render_tir(&db, file);

    assert!(
        output.contains(REST_BINDING_ONLY),
        "`..int` reads element-wise but would type-check against the slice; reject it, got:\n{output}"
    );
    assert!(
        !output.contains("type mismatch"),
        "the shape rejection must preempt the slice-type mismatch cascade, got:\n{output}"
    );
}

#[test]
fn rest_list_type_pattern_is_rejected() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f(xs: int[]) -> int {
    match (xs) {
        [let a, ..int[]] => a,
        _ => 0
    }
}
"#,
    );
    let output = render_tir(&db, file);

    assert!(
        output.contains(REST_BINDING_ONLY),
        "slice-level type tests after `..` are rejected (would need deep runtime list checks), got:\n{output}"
    );
}

#[test]
fn rest_structural_array_is_rejected() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f(xs: int[]) -> int {
    match (xs) {
        [..[let x]] => x,
        _ => 0
    }
}
"#,
    );
    let output = render_tir(&db, file);

    assert!(
        output.contains(REST_BINDING_ONLY),
        "structural destructure of the slice is rejected, got:\n{output}"
    );
}

#[test]
fn rest_class_destructure_is_rejected() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
class Box {
    value int
}

function f(boxes: Box[]) -> int {
    match (boxes) {
        [..Box { value }] => value,
        _ => 0
    }
}
"#,
    );
    let output = render_tir(&db, file);

    assert!(
        output.contains(REST_BINDING_ONLY),
        "class destructure of the slice is rejected, got:\n{output}"
    );
}

#[test]
fn rest_or_pattern_is_rejected() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f(xs: int[]) -> int {
    match (xs) {
        [..(let a | let b)] => 1,
        _ => 0
    }
}
"#,
    );
    let output = render_tir(&db, file);

    assert!(
        output.contains(REST_BINDING_ONLY),
        "or-patterns after `..` are rejected, got:\n{output}"
    );
}

#[test]
fn rest_bind_chain_with_structural_tail_is_rejected() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f(xs: int[]) -> int {
    match (xs) {
        [..let r: [let x]] => x,
        _ => 0
    }
}
"#,
    );
    let output = render_tir(&db, file);

    assert!(
        output.contains(REST_BINDING_ONLY),
        "bind chains may not end in a structural link, got:\n{output}"
    );
}

#[test]
fn rest_binding_non_list_ascription_is_type_mismatch() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f() -> int {
    let [..let rest: int] = [1, 2]
    return 0
}
"#,
    );
    let output = render_tir(&db, file);

    assert!(
        output.contains("type mismatch: expected int[], got int"),
        "the rest slice is int[]; ascribing int is a plain mismatch, got:\n{output}"
    );
    assert!(
        !output.contains(REST_BINDING_ONLY) && !output.contains(OLD_GATE),
        "binding-shaped rests pass the shape check even when the ascription is wrong, got:\n{output}"
    );
}

#[test]
fn nested_bare_rest_is_rejected_once() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f(xs: int[]) -> int {
    match (xs) {
        [..[..]] => 1,
        _ => 0
    }
}
"#,
    );
    let output = render_tir(&db, file);

    assert_eq!(
        output.matches(REST_BINDING_ONLY).count(),
        1,
        "the flattener must not silently collapse `[..[..]]` to `[..]`; one diag, got:\n{output}"
    );
}

#[test]
fn nested_rest_binding_is_rejected_without_name_cascade() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f(xs: int[]) -> int {
    match (xs) {
        [..[..let r]] => r.length(),
        _ => 0
    }
}
"#,
    );
    let output = render_tir(&db, file);

    assert!(
        output.contains(REST_BINDING_ONLY),
        "the flattener must not silently collapse `[..[..let r]]` to `[..let r]`, got:\n{output}"
    );
    assert!(
        !output.contains("unresolved name"),
        "rejected rest bindings must still resolve in the body (one diag, no cascade), got:\n{output}"
    );
}

#[test]
fn rest_empty_array_is_rejected() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f(xs: int[]) -> int {
    match (xs) {
        [let a, ..[]] => a,
        _ => 0
    }
}
"#,
    );
    let output = render_tir(&db, file);

    assert!(
        output.contains(REST_BINDING_ONLY),
        "`..[]` (rest-must-be-empty) must not flatten to a fixed-length pattern, got:\n{output}"
    );
}

#[test]
fn rest_nested_array_with_inner_rest_is_rejected() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f(xs: int[]) -> int {
    match (xs) {
        [let a, ..[let b, ..let r, let c], let d] => a + b + c + d,
        _ => 0
    }
}
"#,
    );
    let output = render_tir(&db, file);

    assert!(
        output.contains(REST_BINDING_ONLY),
        "the flattening showcase must be rejected, not rewritten, got:\n{output}"
    );
    assert!(
        !output.contains("unresolved name"),
        "bindings inside the rejected rest must not cascade, got:\n{output}"
    );
}

#[test]
fn deeply_nested_rest_reports_single_diagnostic() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f(xs: int[]) -> int {
    match (xs) {
        [..[..[..[..[..]]]]] => 1,
        _ => 0
    }
}
"#,
    );
    let output = render_tir(&db, file);

    assert_eq!(
        output.matches(REST_BINDING_ONLY).count(),
        1,
        "reject at the outermost structural link only; no per-level spam, got:\n{output}"
    );
}

#[test]
fn rest_binding_on_non_list_scrutinee_has_no_name_cascade() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function f() -> int {
    let [..let r] = 42
    return r.length()
}
"#,
    );
    let output = render_tir(&db, file);

    assert!(
        !output.contains("unresolved name"),
        "r must still be bound (to some recovery list type) despite the scrutinee error, got:\n{output}"
    );
}
