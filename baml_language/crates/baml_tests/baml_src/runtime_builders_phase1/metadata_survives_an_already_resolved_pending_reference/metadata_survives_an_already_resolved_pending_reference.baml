function main() -> string {
    let inner = reflect.Class.builder("Inner");
    inner.field("value", string.type());
    let pending = inner.type();
    inner.build();

    let outer = reflect.Class.builder("Outer");
    outer.field("nested", pending.meta(alias = "kid", description = "Frozen child"));
    let built = outer.build().as_type().as_class() ?? throw "expected class";
    built.to_baml()
}

test "metadata_survives_an_already_resolved_pending_reference" {
    assert.contains(main(), `@sap.Alias(name = "kid") @sap.Description(text = "Frozen child")`)
}
