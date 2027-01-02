// String length counts characters, `byte_length` counts UTF-8 bytes, and
// `Array.at` reads by index with `null` past the end. Combined in one function
// whose arguments are parameters, so none of it is folded at compile time.

function lsv_measure(s: string, xs: int[]) -> int {
    own second = match (xs.at(1)) {
        borrow v: int => v,
        null => 0,
    };
    s.length() + s.byte_length() + second
}

function lsv_slice_length(s: string, start: int, end: int) -> int {
    s.slice(start, end).length()
}

test "length_byte_length_and_array_at_combine" {
    // 5 characters + 6 bytes + 20
    assert.equal(lsv_measure("héllo", [10, 20, 30]), 31)
}

test "array_at_past_the_end_is_null" {
    assert.equal(lsv_measure("héllo", [10]), 11)
}

test "length_counts_a_four_byte_character_once" {
    assert.equal("héllo 😀".length(), 7)
}

test "slice_length_of_ascii_range" {
    assert.equal(lsv_slice_length("abcdef", 1, 4), 3)
}

test "length_of_unicode_string_plus_slice_length" {
    assert.equal("héllo 😀".length() + lsv_slice_length("abcdef", 1, 4), 10)
}
