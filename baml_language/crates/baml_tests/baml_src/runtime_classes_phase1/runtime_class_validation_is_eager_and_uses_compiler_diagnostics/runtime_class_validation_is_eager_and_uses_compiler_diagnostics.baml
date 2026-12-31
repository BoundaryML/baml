function main() -> string throws never {
    own bad_name = reflect.Class.new("bad name", {}) catch (e) {
        reflect.errors.CompilationError => e.diagnostics[0].code
    };
    own bad_field = reflect.Class.new(
        "BadField",
        {
            "bad field": string.type(),
        },
    ) catch (e) {
        reflect.errors.CompilationError => e.diagnostics[0].code
    };
    own name_code = "name did not throw";
    if (bad_name is string) {
        name_code = bad_name
    }
    own field_code = "field did not throw";
    if (bad_field is string) {
        field_code = bad_field
    }
    return name_code + "|" + field_code;
}

test "runtime_class_validation_is_eager_and_uses_compiler_diagnostics" {
    assert.equal(main(), "E0010|E0010")
}
