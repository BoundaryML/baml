// Arrays returned by string builtins carry their element type at run time.

test "to_code_points_returns_an_int_array" {
    let cps = "hi".to_code_points();
    assert.is_true(cps is int[]);
    assert.equal(reflect.Type.of_value(cps).to_string(), "int[]")
}

test "split_returns_a_string_array" {
    let parts = "a,b,c".split(",");
    assert.is_true(parts is string[]);
    assert.equal(reflect.Type.of_value(parts).to_string(), "string[]")
}

test "lines_returns_a_string_array" {
    let lines = "x\ny".lines();
    assert.is_true(lines is string[]);
    assert.equal(reflect.Type.of_value(lines).to_string(), "string[]")
}
