function make_list() -> string[] throws never {
    ["alpha", "beta"]
}

function main() -> string throws never {
    own f: reflect.SharedFunction<Returns = string[], Throws = never> = make_list;
    own inferred = f.call_dynamic({}) catch (e) {
        _ => ["inferred error"]
    };
    own explicit = f.call_dynamic({}) catch (e) {
        _ => ["explicit error"]
    };
    inferred[0] + ":" + inferred[1] + "|" + explicit[0] + ":" + explicit[1]
}

test "call_any_inferred_and_explicit_list_returns_match" {
    assert.equal(main(), "alpha:beta|alpha:beta")
}
