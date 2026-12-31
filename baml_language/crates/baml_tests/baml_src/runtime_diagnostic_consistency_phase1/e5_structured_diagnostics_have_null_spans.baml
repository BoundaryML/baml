function main() -> string {
    own zero_result = reflect.Union.new([]) catch (e) {
        own reflect.errors.CompilationError { diagnostics } => {
            diagnostics[0].code + ":" + (diagnostics[0].span == null).to_string()
        },
        _ => "wrong-zero-error",
    };
    own zero = if (zero_result is string) {
        zero_result
    } else {
        "zero did not throw"
    };

    own builder = reflect.Class.builder("Duplicate");
    builder.field("x", string.type());
    own duplicate_result = builder.field("x", int.type()) catch (e) {
        own reflect.errors.CompilationError { diagnostics } => {
            diagnostics[0].code + ":" + (diagnostics[0].span == null).to_string()
        },
        _ => "wrong-builder-error",
    };
    own duplicate = if (duplicate_result is string) {
        duplicate_result
    } else {
        "duplicate did not throw"
    };

    own package_result = reflect.Package.compile({ "broken.baml": `class {` }) catch (e) {
        own reflect.errors.CompilationError { diagnostics } => {
            (diagnostics[0].span != null).to_string()
        },
        _ => "wrong-package-error",
    };
    own package_span = if (package_result is string) {
        package_result
    } else {
        "package did not throw"
    };

    zero + "|" + duplicate + "|" + package_span
}

test "e5_structured_diagnostics_have_null_spans" {
    assert.equal(main(), "E0160:true|E0012:true|true")
}
