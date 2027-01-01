// ownership: checked
//
// Lists and maps end what they throw away when they throw it away.

test "clearing a list" {
    own xs = [a(54001), a(54002), a(54003)];
    xs.clear();
    assert.equal(ended(54000), [1, 2, 3]);
    xs.push(a(54004));
    assert.equal(ended(54000), [1, 2, 3]);
}

test "what take_all gives back is still whole" {
    own xs = [a(54101), a(54102)];
    {
        own all = xs.take_all();
        assert.equal(ended(54100), []);
        assert.equal(all.length(), 2);
    }
    assert.equal(ended(54100), [1, 2]);
}

test "the part that splice replaces" {
    own xs = [a(54201), a(54202), a(54203), a(54204)];
    xs.splice(1, 2, [a(54205)]);
    assert.equal(ended(54200), [2, 3]);
    xs.splice(-1, 9, []);
    assert.equal(ended(54200), [2, 3, 4]);
    xs.splice(0, 0, [a(54206)]);
    assert.equal(ended(54200), [2, 3, 4]);
    assert.equal(xs.map((x) -> { x.id }), [54206, 54201, 54205]);
}

test "what a list doesn't take ends" {
    own xs = [a(54301)];
    own n = xs.insert(a(54302), 9) catch (e) {
        baml.errors.InvalidArgument => -1,
    };
    assert.equal(n, -1);
    assert.equal(ended(54300), [2]);
    xs.splice(9, 1, [a(54303), a(54304)]) catch (e) {
        baml.errors.InvalidArgument => null,
    };
    assert.equal(ended(54300), [2, 3, 4]);
    assert.equal(xs.insert(a(54305), 1), 2);
    assert.equal(ended(54300), [2, 3, 4]);
}

test "sorting ends nothing" {
    own xs = [a(54403), a(54401), a(54402)];
    xs.sort_by((x, y) -> { x.id.cmp(y.id) });
    xs.sort_by_key((x) -> { -x.id });
    assert.equal(ended(54400), []);
    assert.equal(xs.map((x) -> { x.id }), [54403, 54402, 54401]);
}

test "clearing a map, and replacing a value" {
    own m = { "x": a(54501), "y": a(54502) };
    m.set("x", a(54503));
    assert.equal(ended(54500), [1]);
    m.clear();
    assert.equal(ended(54500), [1, 3, 2]);
    assert.equal(m.length(), 0);
}

test "a default that the map doesn't need" {
    own m = { "x": a(54601) };
    {
        borrow x = m.get_or_insert("x", a(54602));
        assert.equal(x.id, 54601);
    }
    assert.equal(ended(54600), [2]);
    {
        borrow y = m.get_or_insert("y", a(54603));
        assert.equal(y.id, 54603);
    }
    assert.equal(ended(54600), [2]);
    drop m;
    assert.equal(ended(54600), [2, 1, 3]);
}
