// Tests for `Object::Type` structural equality via `reflect.Type.of`.
//
// Converted from crates/baml_tests/tests/type_reflection.rs.
//
// The direct test-block comparisons below also guard the local-boxing fix.

class Foo {
    x: int,
}

class Bar {
    y: string,
}

// ─── Equality / inequality tests ─────────────────────────────────────────────

function eq_type_values_same_fn() -> bool {
    let a = reflect.Type.of<Foo>();
    let b = reflect.Type.of<Foo>();
    a == b
}

test "eq_type_values_same" {
    assert.is_true(eq_type_values_same_fn())
}

function eq_type_values_different_fn() -> bool {
    let a = reflect.Type.of<Foo>();
    let b = reflect.Type.of<Bar>();
    a == b
}

test "eq_type_values_different" {
    assert.is_true(!eq_type_values_different_fn())
}

function neq_type_values_same_fn() -> bool {
    let a = reflect.Type.of<Foo>();
    let b = reflect.Type.of<Foo>();
    a != b
}

test "neq_type_values_same" {
    assert.is_true(!neq_type_values_same_fn())
}

function neq_type_values_different_fn() -> bool {
    let a = reflect.Type.of<Foo>();
    let b = reflect.Type.of<Bar>();
    a != b
}

test "neq_type_values_different" {
    assert.is_true(neq_type_values_different_fn())
}

// Type equality is equivalence of canonical forms, so union order is
// irrelevant in both function and test-block contexts.
function union_order_eq_fn() -> bool {
    reflect.Type.of<int | string>() == reflect.Type.of<string | int>()
}

test "union_order_eq_canonical_in_function" {
    assert.is_true(union_order_eq_fn())
}

test "union_order_eq_canonical_in_test_block" {
    let a = reflect.Type.of<int | string>();
    let b = reflect.Type.of<string | int>();
    assert.is_true(a == b)
}

test "permuted union equality operators agree" {
    let a = reflect.Type.of<int | string>();
    let b = reflect.Type.of<string | int>();
    assert.is_true(a == b && !(a != b))
}

function foo_type() -> reflect.Type {
    Foo.type()
}

test "static declaration identity survives evaluation and a helper boundary" {
    assert.is_true(
        Foo.type() == Foo.type()
            && Foo.type() == foo_type()
            && foo_type() == foo_type(),
    )
}

test "optional and explicit null union share a static identity" {
    assert.is_true(reflect.Type.of<string?>() == reflect.Type.of<string | null>())
}
