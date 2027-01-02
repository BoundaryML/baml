// Tests for null handling — optional chaining, safe assignment, null coalescing.
//
// Converted from crates/baml_tests/tests/null_handling.rs.
//
// All test bodies use helper functions with parameters (the Rust tests do the
// same, to prevent the compiler from narrowing nullable types at compile time).
// Results are declared as optional types.

class NhProfile {
    mut name: string
    address: string?
    scores: int[]?
    settings: map<string, string>?
}

class NhUser {
    mut id: int
    mut profile: NhProfile?
}

class NhNode {
    mut value: int
    next: NhNode?
    children: NhNode[]?
    labels: map<string, NhNode>?
}

// ============================================================================
// 1. LHS safe assignment: skip-vs-write
// ============================================================================

function nh_safe_assign_null(own user: NhUser?) -> string? {
    user?.profile?.name = "updated";
    user?.profile?.name
}

function nh_run_safe_assign_null() -> string? {
    nh_safe_assign_null(null)
}

test "safe_assign_null_skips" {
    assert.equal(nh_run_safe_assign_null(), null)
}

function nh_safe_assign_non_null(own user: NhUser?) -> string? {
    user?.profile?.name = "updated";
    user?.profile?.name
}

function nh_run_safe_assign_non_null() -> string? {
    nh_safe_assign_non_null(NhUser {
        id: 1,
        profile: NhProfile { name: "old", address: null, scores: null, settings: null },
    })
}

test "safe_assign_non_null_writes" {
    assert.equal(nh_run_safe_assign_non_null(), "updated")
}

function nh_compound_assign_null(own user: NhUser?) -> int? {
    user?.id += 1;
    user?.id
}

function nh_run_compound_assign_null() -> int? {
    nh_compound_assign_null(null)
}

test "compound_assign_null_skips" {
    assert.equal(nh_run_compound_assign_null(), null)
}

function nh_compound_assign_non_null(own user: NhUser?) -> int? {
    user?.id += 1;
    user?.id
}

function nh_run_compound_assign_non_null() -> int? {
    nh_compound_assign_non_null(NhUser { id: 10, profile: null })
}

test "compound_assign_non_null_increments" {
    assert.equal(nh_run_compound_assign_non_null(), 11)
}

function nh_safe_assign_index_null(own items: int[]?) -> int? {
    items?.[0] = 42;
    items?.[0]
}

function nh_run_safe_assign_index_null() -> int? {
    nh_safe_assign_index_null(null)
}

test "safe_assign_index_null_skips" {
    assert.equal(nh_run_safe_assign_index_null(), null)
}

function nh_safe_assign_index_non_null(own items: int[]?) -> int? {
    items?.[0] = 42;
    items?.[0]
}

function nh_run_safe_assign_index_non_null() -> int? {
    nh_safe_assign_index_non_null([0, 1, 2])
}

test "safe_assign_index_non_null_writes" {
    assert.equal(nh_run_safe_assign_index_non_null(), 42)
}

// ============================================================================
// 2. ?? lazy RHS evaluation
// ============================================================================

function nh_null_coalesce_lazy_non_null(value: int?) -> int {
    own counter = 0;
    borrow mut bump = () -> int |mut counter| { counter += 1; counter };
    own result = value ?? bump();
    drop bump;
    // result should be 42 (LHS), counter should still be 0 (RHS never called)
    result * 10 + counter
}

function nh_run_null_coalesce_lazy_non_null() -> int {
    nh_null_coalesce_lazy_non_null(42)
}

test "null_coalesce_lazy_rhs_skips_side_effects" {
    assert.equal(nh_run_null_coalesce_lazy_non_null(), 420)
}

function nh_null_coalesce_null_lhs(value: int?) -> int {
    own counter = 0;
    borrow mut bump = () -> int |mut counter| { counter += 1; counter };
    own result = value ?? bump();
    drop bump;
    // result should be 1 (from bump), counter should be 1
    result * 10 + counter
}

function nh_run_null_coalesce_null_lhs() -> int {
    nh_null_coalesce_null_lhs(null)
}

test "null_coalesce_null_lhs_evaluates_rhs" {
    assert.equal(nh_run_null_coalesce_null_lhs(), 11)
}

function nh_null_coalesce_self_local(input: int?) -> int {
    own value = 7;
    value = input ?? value;
    value
}

test "null_coalesce_rhs_reads_old_local_destination" {
    assert.equal(nh_null_coalesce_self_local(null), 7);
    assert.equal(nh_null_coalesce_self_local(42), 42)
}

function nh_null_coalesce_self_field(input: int?) -> int {
    own node = NhNode { value: 9, next: null, children: null, labels: null };
    node.value = input ?? node.value;
    node.value
}

test "null_coalesce_rhs_reads_old_field_destination" {
    assert.equal(nh_null_coalesce_self_field(null), 9);
    assert.equal(nh_null_coalesce_self_field(42), 42)
}

// ============================================================================
// 3. Combined: compound assign through mixed chain with ??-provided fallback
// ============================================================================

function nh_combined_rhs_null(own node: NhNode?, items: int[]?) -> int? {
    node?.value += items?.[0] ?? 1;
    node?.value
}

function nh_run_combined_rhs_null() -> int? {
    nh_combined_rhs_null(
        NhNode { value: 10, next: null, children: null, labels: null },
        null,
    )
}

test "combined_compound_assign_rhs_null_uses_fallback" {
    assert.equal(nh_run_combined_rhs_null(), 11)
}

function nh_combined_lhs_null(own node: NhNode?, items: int[]?) -> int? {
    node?.value += items?.[0] ?? 1;
    node?.value
}

function nh_run_combined_lhs_null() -> int? {
    nh_combined_lhs_null(null, [5])
}

test "combined_compound_assign_lhs_null_skips" {
    assert.equal(nh_run_combined_lhs_null(), null)
}

// Regression (CodeRabbit): optional member access on a MULTI-member nullable
// union `(A | B)?.field` must strip null from the receiver and route through
// the union (not a single class).
// A shared member accessed on a union (`(NhCat | NhDog).sound`) is reachable
// only through an interface both arms implement.
interface NhHasSound { sound: string }

class NhCat {
    sound: string
    implements NhHasSound {}
}

class NhDog {
    sound: string
    implements NhHasSound {}
}

function nh_multi_union_optional_access(animal: (NhCat | NhDog)?) -> string? {
    animal?.sound
}

function nh_run_multi_union_optional_access() -> string? {
    nh_multi_union_optional_access(NhCat { sound: "meow" })
}

test "multi_union_optional_access" {
    assert.equal(nh_run_multi_union_optional_access(), "meow")
}

class NullIndexSide { mut hits: int
  function v(mut self) -> int throws never { self.hits += 1; 9 } }
interface NullIndexNamed { mut n: int }
class NullIndexItem { mut n: int
  implements NullIndexNamed { n as n } }
type MaybeIndex = int?;

function null_index_store(own xs: int[]?, i: int?, mut s: NullIndexSide) -> int[]? { xs?.[i] = s.v(); xs }
function null_index_add(own xs: int[]?, i: int?, mut s: NullIndexSide) -> int[]? { xs?.[i] += s.v(); xs }
function null_index_alias(own xs: int[]?, i: MaybeIndex) -> int[]? { xs?.[i] = 9; xs }
function null_index_map(own m: map<string, int>?, k: string?) -> map<string, int>? { m?.[k] = 9; m }
function null_index_field(own xs: NullIndexItem[]?, i: int?) -> int? { xs?.[i].n = 9; xs?.[0].n }
function null_index_interface_field(own xs: NullIndexNamed[]?, i: int?) -> int? { xs?.[i].n += 9; xs?.[0].n }

// A null index skips a store the way it makes a read null, right side included.
test "a store through an optional index skips a null index" {
  own s = NullIndexSide { hits: 0 };
  assert.equal(null_index_store([1, 2], null, mut s), [1, 2]);
  assert.equal(null_index_add([1, 2], null, mut s), [1, 2]);
  assert.equal(s.hits, 0);
  assert.equal(null_index_store([1, 2], 1, mut s), [1, 9]);
  assert.equal(null_index_add([1, 2], 0, mut s), [10, 2]);
  assert.equal(null_index_store(null, 0, mut s), null);
  assert.equal(s.hits, 2)
}
test "a null index skips the store for an alias a map and a field" {
  assert.equal(null_index_alias([1, 2], null), [1, 2]);
  assert.equal(null_index_alias([1, 2], 0), [9, 2]);
  assert.equal(null_index_map({ "a": 1 }, null), { "a": 1 });
  assert.equal(null_index_map({ "a": 1 }, "a"), { "a": 9 });
  assert.equal(null_index_field([NullIndexItem { n: 1 }], null), 1);
  assert.equal(null_index_field([NullIndexItem { n: 1 }], 0), 9);
  assert.equal(null_index_interface_field([NullIndexItem { n: 1 }], null), 1);
  assert.equal(null_index_interface_field([NullIndexItem { n: 1 }], 0), 10)
}

test "a literal null index reads null and stores nothing" {
  own xs: int[]? = [1, 2];
  own m: map<string, int>? = { "a": 1 };
  own empty: int[]? = [];
  xs?.[null] = 9;
  m?.[null] = 9;
  assert.equal(xs, [1, 2]);
  assert.equal(m, { "a": 1 });
  assert.equal(xs?.[null], null);
  assert.equal(m?.[null], null);
  assert.equal(empty?.[null], null)
}
