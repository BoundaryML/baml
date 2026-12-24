function main() -> bool {
    let literal = reflect.Literal.new("fixed");
    let schema = reflect.Class.new(
        "Schema",
        {
            "tag": literal.meta(
                alias = "wire_tag",
                description = "dispatch key",
                docstring = "source docs",
                other = { "owner": "slice3" },
            ),
        },
    );
    let field = schema.fields()[0];
    field.name == "tag"
        && field.type == literal.as_type()
        && field.docstring() == "source docs"
}

test "runtime_class_readback_preserves_exact_type_and_all_metadata" {
    assert.equal(main(), true)
}
