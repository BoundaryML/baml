function main() -> string {
    own left = reflect.Class.new(
        "Ordered",
        { "a": int.type(), "b": string.type() },
    );
    own right = reflect.Class.new(
        "Ordered",
        { "b": string.type(), "a": int.type() },
    );
    own literal = reflect.Literal.new("fixed");
    own union = reflect.Union.new([literal, int.type()]);
    own map_t = reflect.Map.new(string.type(), union);
    own array_t = map_t.array();
    own optional_t = array_t.optional();
    own empty = reflect.Class.new("Empty", {});
    own source = left.to_baml();
    return source
        + "\n<RIGHT>\n"
        + right.to_baml()
        + "\n<OPTIONAL>\n"
        + optional_t.to_baml()
        + "\n<FLAGS>"
        + (left != right).to_string()
        + "|"
        + (source == left.to_baml()).to_string()
        + "|"
        + (literal.as_type().as_literal() != null).to_string()
        + "|"
        + (union.as_type().as_union() != null).to_string()
        + "|"
        + (map_t.as_type().as_map() != null).to_string()
        + "|"
        + (array_t.as_type().as_array() != null).to_string()
        + "|"
        + (optional_t.as_type().as_union() != null).to_string()
        + "|"
        + (empty.fields().length() == 0).to_string();
}

test "class_order_identity_composites_and_to_baml_are_canonical" {
    assert.equal(
        main(),
        "class Ordered {\n  a: int\n  b: string\n}\n<RIGHT>\nclass Ordered {\n  b: string\n  a: int\n}\n<OPTIONAL>\ntype RuntimeType = map<string, \"fixed\" | int>[]?\n<FLAGS>true|true|true|true|true|true|true|true",
    )
}
