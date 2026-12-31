function empty() -> map<string, int> {
    return map {};
}

function nested() -> map<string, int[]> {
    return map {"values": []};
}

function fail() -> void throws map<string, int> {
    throw map {};
}

test "explicit_maps_construct_and_mutate" {
    own explicit: map<string, int> = map {};
    own implicit: map<string, int> = {};
    explicit["answer"] = 42;
    implicit["answer"] = 42;
    assert.equal(explicit, implicit)
    assert.equal(explicit["answer"], 42)
}

test "explicit_maps_quoted_keys_and_nesting" {
    own answer = 42;
    own explicit = map {"answer": answer, "other": 7, "quoted-key": 9};
    own implicit = {"answer": answer, "other": 7, "quoted-key": 9};
    assert.equal(explicit, implicit)
    assert.equal(explicit["answer"], 42)
    assert.equal(explicit["other"], 7)
    assert.equal(explicit["quoted-key"], 9)
    assert.equal(nested()["values"].length(), 0)
}

test "explicit_maps_return_and_throw" {
    own result = empty();
    assert.equal(result.length(), 0)
    own caught = fail() catch (e) {
        map<string, int> => e.length(),
    };
    assert.equal(caught, 0)
}

function blockValue() -> int {
    own value = { own result = 42; result };
    if (true) {}
    value
}

class Box {
    value: int
}

test "explicit_maps_do_not_change_blocks_or_classes" {
    own box = Box {value: 42};
    assert.equal(box.value, blockValue())
}
