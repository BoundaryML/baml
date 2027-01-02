function greet(name: string, excited: bool = false) -> string throws never {
    return name;
}

function main() -> int throws never {
    own f: reflect.SharedFunction<Returns = string, Throws = never> = greet;
    own missing = f.call_dynamic({}) catch (e) {
        reflect.InvalidArgumentError => 1,
        reflect.errors.CompilationError => 100,
    };
    own ty = f.call_dynamic({ "name": 42 }) catch (e) {
        reflect.InvalidArgumentError => 1,
        reflect.errors.CompilationError => 100,
    };
    own key = f.call_dynamic({ "name": "x", "volume": 11 }) catch (e) {
        reflect.InvalidArgumentError => 1,
        reflect.errors.CompilationError => 100,
    };
    own opt_ty = f.call_dynamic({ "name": "x", "excited": "yes" }) catch (e) {
        reflect.InvalidArgumentError => 1,
        reflect.errors.CompilationError => 100,
    };
    own failures = 0;
    if (missing is int) {
        failures = failures + missing
    }
    if (ty is int) {
        failures = failures + ty
    }
    if (key is int) {
        failures = failures + key
    }
    if (opt_ty is int) {
        failures = failures + opt_ty
    }
    return failures;
}

test "call_any_rejects_missing_key_and_type_mismatches" {
    assert.equal(main(), 4)
}
