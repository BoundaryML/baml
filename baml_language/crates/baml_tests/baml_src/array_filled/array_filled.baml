// Runtime coverage for the `baml.Array.filled(n, value)` stdlib constructor
// (`baml/containers.baml`). Confirms it allocates a runtime-sized array
// pre-initialized to `value`, widens the element type from `value`, and clamps
// non-positive `n` to an empty array.
//
// Converted from crates/bex_engine/tests/array_filled.rs. Each Rust test's
// `function main()` becomes a top-level helper named after the test — the VM
// boxes `test`-block locals (a local compares unequal to a literal), so every
// value under test is produced by a function call and asserted on directly.

// ─── array_filled_length_and_value ────────────────────────────────────────────

// `baml.Array.filled(n, value)` returns an array of length `n` with every slot
// set to `value` (the canonical zero-initialized buffer use case).
function array_filled_length_and_value() -> int {
    own xs = baml.Array.filled(5, 0);
    own total = xs.length();
    for (borrow x in xs) {
        if (x != 0) { total += 100; }
    }
    total
}

test "array_filled_length_and_value" {
    assert.equal(array_filled_length_and_value(), 5)
}

// ─── array_filled_non_positive_is_empty ───────────────────────────────────────

// A non-positive `n` clamps to an empty array rather than panicking.
function array_filled_non_positive_is_empty() -> int {
    baml.Array.filled(0, 7).length() + baml.Array.filled(-3, 7).length()
}

test "array_filled_non_positive_is_empty" {
    assert.equal(array_filled_non_positive_is_empty(), 0)
}

// ─── array_filled_infers_element_type ─────────────────────────────────────────

// The element type is inferred from `value`, so a string fill yields a
// `string[]` whose entries are usable as strings.
function array_filled_infers_element_type() -> string {
    own xs = baml.Array.filled(3, "ab");
    xs.join("-")
}

test "array_filled_infers_element_type" {
    assert.equal(array_filled_infers_element_type(), "ab-ab-ab")
}

// ─── array_filled_mutable_value_clones_each_slot ──────────────────────────────

// Filling with a cloneable mutable value clones it independently into each slot:
// mutating one inner array does not affect the others, so after one push the
// row lengths are 2 + 1 + 1 = 4.
function array_filled_mutable_value_clones_each_slot() -> int {
    own rows: int[][] = baml.Array.filled(3, [0]);
    if (rows.length() == 0) {
        return 0;
    }
    rows[0].push(1);
    own total = 0;
    for (borrow row in rows) {
        total += row.length();
    }
    total
}

test "array_filled_mutable_value_clones_each_slot" {
    assert.equal(array_filled_mutable_value_clones_each_slot(), 4)
}
