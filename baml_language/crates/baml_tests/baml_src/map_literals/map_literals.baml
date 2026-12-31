function empty() -> map<string, int> {
    return {};
}

function nested() -> map<string, int[]> {
    return {"values": []};
}

function fail() -> void throws map<string, int> {
    throw {};
}

test "map_literals_construct_and_mutate" {
    let values: map<string, int> = {};
    values["answer"] = 42;
    assert.equal(values["answer"], 42)
}

test "map_literals_quoted_keys_and_nesting" {
    let answer = 42;
    let values = {"answer": answer, "other": 7, "quoted-key": 9};
    assert.equal(values["answer"], 42)
    assert.equal(values["other"], 7)
    assert.equal(values["quoted-key"], 9)
    assert.equal(nested()["values"].length(), 0)
}

test "map_literals_return_and_throw" {
    let result = empty();
    assert.equal(result.length(), 0)
    let caught = fail() catch (e) {
        map<string, int> => e.length(),
    };
    assert.equal(caught, 0)
}

function blockValue() -> int {
    let value = { let result = 42; result };
    if (true) {}
    value
}

class Box {
    value: int
}

test "map_literals_are_not_blocks_or_classes" {
    let box = Box {value: 42};
    assert.equal(box.value, blockValue())
}
