function greet(name: string) -> string throws never {
    return name;
}

function main() -> string throws never {
    own f: reflect.SharedFunction<Returns = string, Throws = never> = greet;
    own bad_value = f.call_dynamic({ "name": 42 }) catch (e) {
        reflect.InvalidArgumentError => {
            e.argument + ":" + e.expected.to_string() + "|" + e.got.to_string()
        },
        reflect.errors.CompilationError => "unexpected-compilation-error",
    };
    own missing = f.call_dynamic({}) catch (e) {
        reflect.InvalidArgumentError => {
            e.argument + ":" + e.expected.to_string() + "|" + e.got.to_string()
        },
        reflect.errors.CompilationError => "unexpected-compilation-error",
    };
    own out = "?";
    if (bad_value is string) {
        out = bad_value
    }
    if (missing is string) {
        out = out + "/" + missing
    }
    return out;
}

test "call_any_invalid_argument_error_carries_types" {
    assert.equal(main(), "name:string|int/name:string|never")
}
