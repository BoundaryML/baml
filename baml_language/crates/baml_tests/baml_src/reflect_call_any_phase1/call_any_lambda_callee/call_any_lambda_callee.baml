function main() -> int throws never {
    own double = (x: int) -> int throws never {
        x * 2
    };
    own f: reflect.SharedFunction<Returns = int, Throws = never> = double;
    return f.call_dynamic({ "x": 21 }) catch (e) {
        _ => -1
    };
}

test "call_any_lambda_callee" {
    assert.equal(main(), 42)
}
