// `if (v)` and `!v` on a value held as `unknown` must agree with the typed
// forms for every kind of value.

class TuThing {
    x: int,
}

function tu_check(label: string, v: unknown, expected_truthy: bool) -> string throws never {
    let t = if (v) { true } else { false };
    let n = !v;
    if (t == expected_truthy && n == !expected_truthy) {
        ""
    } else {
        `${label}:t=${t},n=${n}`
    }
}

test "falsy_values_through_unknown" {
    let empty_arr: int[] = [];
    let empty_map: map<string, int> = {};
    let empty_bytes = baml.Uint8Array.zeroes(0);
    assert.equal(tu_check("false", false, false), "");
    assert.equal(tu_check("null", null, false), "");
    assert.equal(tu_check("0", 0, false), "");
    assert.equal(tu_check("0n", 0n, false), "");
    assert.equal(tu_check("0.0", 0.0, false), "");
    assert.equal(tu_check("-0.0", -0.0, false), "");
    assert.equal(tu_check("empty_str", "", false), "");
    assert.equal(tu_check("empty_arr", empty_arr, false), "");
    assert.equal(tu_check("empty_map", empty_map, false), "");
    assert.equal(tu_check("empty_bytes", empty_bytes, false), "")
}

test "truthy_values_through_unknown" {
    let non_empty_arr: int[] = [1];
    let non_empty_map: map<string, int> = { "a": 1 };
    let non_empty_bytes = baml.Uint8Array.zeroes(2);
    let nan = 0.0 / 0.0;
    assert.equal(tu_check("true", true, true), "");
    assert.equal(tu_check("1", 1, true), "");
    assert.equal(tu_check("1n", 1n, true), "");
    assert.equal(tu_check("1.5", 1.5, true), "");
    assert.equal(tu_check("NaN", nan, true), "");
    assert.equal(tu_check("str", "a", true), "");
    assert.equal(tu_check("arr", non_empty_arr, true), "");
    assert.equal(tu_check("map", non_empty_map, true), "");
    assert.equal(tu_check("bytes", non_empty_bytes, true), "");
    assert.equal(tu_check("inst", TuThing { x: 0 }, true), "")
}
