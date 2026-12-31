// `to_baml()` parenthesizes a function type inside a list or a union. Without
// the parentheses the suffix belongs to the function's `throws` type.

test "to_baml_parenthesizes_a_function_list_element" {
    assert.equal(
        reflect.Type.of<(() -> int throws never)[]>().to_baml(),
        "type RuntimeType = (() -> int throws never)[]",
    )
}

test "to_baml_parenthesizes_a_function_union_member" {
    assert.equal(
        reflect.Type.of<(() -> int throws never) | string>().to_baml(),
        "type RuntimeType = (() -> int throws never) | string",
    )
}

test "to_baml_parenthesizes_an_optional_function" {
    assert.equal(
        reflect.Type.of<(() -> int throws never)?>().to_baml(),
        "type RuntimeType = (() -> int throws never)?",
    )
}
