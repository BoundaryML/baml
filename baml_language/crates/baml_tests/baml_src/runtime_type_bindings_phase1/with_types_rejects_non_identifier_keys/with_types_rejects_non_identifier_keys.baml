function main() -> string {
    own dynamic_t = reflect.Class.new("Dynamic", { "value": string.type() });
    own base = reflect.Package.compile({ "empty.baml": "" });
    own result = base.with_types({ "not an identifier": dynamic_t }) catch (e) {
        reflect.errors.CompilationError => e.diagnostics[0].code
    };
    if (result is string) {
        result
    } else {
        "invalid key was accepted"
    }
}

test "with_types_rejects_non_identifier_keys" {
    assert.equal(main(), "E0010")
}
