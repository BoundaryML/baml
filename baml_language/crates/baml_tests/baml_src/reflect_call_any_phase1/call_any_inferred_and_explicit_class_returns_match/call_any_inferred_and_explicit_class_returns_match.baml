class Result {
    value: string,
}

function make_result() -> Result throws never {
    Result { value: "hello" }
}

function inferred() -> Result throws never {
    own f: reflect.SharedFunction<Returns = Result, Throws = never> = make_result;
    f.call_dynamic({}) catch (e) {
        _ => Result { value: "inferred error" }
    }
}

function explicit() -> Result throws never {
    own f: reflect.SharedFunction<Returns = Result, Throws = never> = make_result;
    f.call_dynamic({}) catch (e) {
        _ => Result { value: "explicit error" }
    }
}

function main() -> string throws never {
    inferred().value + "|" + explicit().value
}

test "call_any_inferred_and_explicit_class_returns_match" {
    assert.equal(main(), "hello|hello")
}
