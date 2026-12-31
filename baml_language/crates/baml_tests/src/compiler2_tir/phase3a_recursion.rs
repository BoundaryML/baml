//! Phase 3B-18/19 cycle validation tests.
//!
//! Tests that invalid (unguarded) type alias cycles produce diagnostics,
//! while valid recursive types (guarded by containers) are accepted.

use super::support::render_labeled_cases;

#[test]
fn type_alias_unguarded_scc_matrix() {
    insta::assert_snapshot!(render_labeled_cases(&[
        ("type_alias_direct_self_reference", "type A = A",),
        ("type_alias_mutual_recursion", "type A = B\ntype B = A",),
        (
            "type_alias_indirect_cycle_three",
            "type A = B\ntype B = C\ntype C = A",
        ),
    ]));
}

#[test]
fn invalid_alias_used_downstream() {
    insta::assert_snapshot!(render_labeled_cases(&[(
        "type_alias_cycle_used_in_function",
        "type Loop = Loop\nfunction f(x: Loop) -> Loop { return x; }",
    )]));
}

#[test]
fn type_alias_nonstructural_guard_matrix() {
    insta::assert_snapshot!(render_labeled_cases(&[
        ("type_alias_optional_self_reference", "type A = A?"),
        ("type_alias_union_with_base_case", "type A = A | string",),
        (
            "type_alias_mutual_cycle_through_optional",
            "type A = B?\ntype B = A",
        ),
    ]));
}

#[test]
fn type_alias_structural_guard_matrix() {
    insta::assert_snapshot!(render_labeled_cases(&[
        (
            "type_alias_valid_recursive_via_container",
            "type JSON = string | int | bool | null | JSON[] | map<string, JSON>",
        ),
        ("type_alias_list_in_union", "type A = A[] | string"),
        ("type_alias_optional_list_self_reference", "type A = A[]?",),
        (
            "type_alias_map_in_union",
            "type A = map<string, A> | string",
        ),
        (
            "type_alias_mutual_cycle_through_list",
            "type A = B[]\ntype B = A",
        ),
    ]));
}
