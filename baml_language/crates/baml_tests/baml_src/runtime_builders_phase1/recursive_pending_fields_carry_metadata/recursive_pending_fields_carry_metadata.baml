function main() -> string {
    let node = reflect.Class.builder("Node");
    let next = node.type().optional();
    node.field("label", string.type());
    node.field("next", next.meta(alias = "child", description = "Recursive child"));

    let built = node.build().as_type().as_class() ?? throw "expected class";
    built.to_baml()
}

test "recursive_pending_fields_carry_metadata" {
    let rendered = main();
    assert.contains(rendered, "label string");
    assert.contains(rendered, `next Node? @sap.Alias(name = "child") @sap.Description(text = "Recursive child")`)
}
