function main() -> bool {
    let literal = reflect.Literal.new("fixed");
    let schema = reflect.Class.new(
        "Schema",
        {
            "tag": literal,
        },
    );
    let field = schema.fields()[0];
    field.name == "tag"
        && field.type == literal.as_type()
        && field.docstring() == null
}

test "runtime_class_readback_preserves_exact_type_and_all_metadata" {
    assert.equal(main(), true)
}
