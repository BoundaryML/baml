// ownership: checked
//
// Errors that are caught, replaced or on their way while something else runs.

class E {
    id: int

    implements baml.Drop {
        function drop(last self) -> void throws never {
            note(self.id);
        }
    }
}

class Bad {
    mut e: E
}

class Other {
    text: string
}

class Wrap {
    inner: Bad
}

class Twin {
    mut first: E
    mut second: E
}

function e(id: int) -> E {
    E { id: id }
}

function fail_with(id: int) -> void throws Bad {
    throw Bad { e: e(id) };
}

function bang() -> E throws Other {
    throw Other { text: "boom" };
}

function see(e: E) -> int {
    e.id
}

function catches_inside() -> void {
    bang() catch (x) {
        Other => e(8400)
    };
}

test "a catch inside an arm leaves the caught error alone" {
    fail_with(8501) catch (x) {
        Bad => {
            catches_inside();
            bang() catch (y) {
                Other => e(8502)
            };
            assert.equal(ended(8500), [2]);
            assert.equal(see(x.e), 8501);
        }
    };
    assert.equal(ended(8500), [2, 1]);
}

test "a defer that catches its own error" {
    {
        defer {
            bang() catch (x) {
                Other => e(8602)
            };
        }
        fail_with(8601);
    } catch (x) {
        Bad => {
            assert.equal(ended(8600), [2]);
            assert.equal(see(x.e), 8601);
        }
    };
    assert.equal(ended(8600), [2, 1]);
}

function wraps() -> void throws Wrap {
    fail_with(8701) catch (x) {
        Bad => throw Wrap { inner: x }
    };
}

test "an error inside a new one" {
    wraps() catch (_) {
        own w: Wrap => {
            assert.equal(ended(8700), []);
            assert.equal(see(w.inner.e), 8701);
        }
    };
    assert.equal(ended(8700), [1]);
}

function again() -> void throws Bad {
    fail_with(8801) catch (_) {
        own x: Bad => throw x
    };
}

test "an error thrown again by another name" {
    again() catch (x) {
        Bad => {
            assert.equal(ended(8800), []);
            assert.equal(see(x.e), 8801);
        }
    };
    assert.equal(ended(8800), [1]);
}

function three() -> void throws Bad {
    defer {
        fail_with(8903);
    }
    defer {
        fail_with(8902);
    }
    fail_with(8901);
}

test "two defers that fail after each other" {
    three() catch (x) {
        Bad => {
            assert.equal(x.e.id, 8903);
            assert.equal(ended(8900), []);
        }
    };
    assert.equal(ended(8900), [1, 2, 3]);
}

test "a spread, and then an error" {
    {
        own old = Twin { first: e(9001), second: e(9002) };
        own new = Twin { ...old, second: bang() };
        see(new.first);
    } catch (x) {
        Other => {}
    };
    assert.equal(ended(9000), [1, 2]);
    {
        own xs = [e(9003)];
        own ys = [...xs, bang()];
        see(ys[0]);
    } catch (x) {
        Other => {}
    };
    assert.equal(ended(9000), [1, 2, 3]);
    {
        own m = { ...{ "a": e(9004) }, "b": bang() };
        see(m["a"]);
    } catch (x) {
        _ => {}
    };
    assert.equal(ended(9000), [1, 2, 3, 4]);
}

test "a field that a later spread replaces" {
    own old = Twin { first: e(9101), second: e(9102) };
    own new = Twin { first: e(9103), ...old };
    assert.equal(ended(9100), [3]);
    assert.equal(new.first.id, 9101);
    own newer = Twin { ...new, ...Twin { first: e(9104), second: e(9105) } };
    assert.equal(ended(9100), [3]);
    drop newer;
    assert.equal(ended(9100), [3, 4, 5]);
    drop new;
    assert.equal(ended(9100), [3, 4, 5, 1, 2]);
}

test "an entry that a later one replaces" {
    own m = { "k": e(9201), "l": e(9202) };
    own n = { ...m, "k": e(9203) };
    assert.equal(ended(9200), [1]);
    drop n;
    assert.equal(ended(9200), [1, 3, 2]);
    own o = { "k": e(9204), ...{ "k": e(9205) } };
    assert.equal(ended(9200), [1, 3, 2, 4]);
}

test "an assignment that fails" {
    {
        own xs = [e(9301)];
        xs[5] = e(9302);
    } catch (x) {
        baml.panics.IndexOutOfBounds => {}
    };
    own both = ended(9300);
    assert.equal(both.length(), 2);
    {
        own xs = [e(9303)];
        own y = e(9304);
        xs[5] = y;
    } catch (x) {
        baml.panics.IndexOutOfBounds => {}
    };
    assert.equal(ended(9300).length(), 4);
}

function with_default(n: int = see(e(9401))) -> int {
    n
}

function fails_in_default(own x: E, n: int = [1][5]) -> int {
    n
}

test "the default of a parameter" {
    assert.equal(with_default(), 9401);
    assert.equal(ended(9400), [1]);
    fails_in_default(e(9402)) catch (x) {
        baml.panics.IndexOutOfBounds => 0
    };
    assert.equal(ended(9400), [1, 2]);
}

test "an error behind one that the failing cleanup caught" {
    {
        defer {
            fail_with(9502) catch (a) {
                Bad => fail_with(9503)
            };
        }
        fail_with(9501);
    } catch (x) {
        Bad => {
            assert.equal(x.e.id, 9503);
            assert.equal(ended(9500), [2]);
        }
    };
    assert.equal(ended(9500), [2, 1, 3]);
}

class Panics {
    id: int

    implements baml.Drop {
        function drop(last self) -> void throws never {
            note(self.id);
            [1][5];
        }
    }
}

test "an error whose cleanup is a drop that panics" {
    {
        own p = Panics { id: 9602 };
        fail_with(9601);
    } catch (x) {
        baml.panics.IndexOutOfBounds => assert.equal(ended(9600), [2]),
        Bad => assert.equal(1, 2)
    };
    assert.equal(ended(9600), [2, 1]);
}

function three_defaults(n: int = [1][5], own x: E = e(9709), own y: E = e(9708)) -> int {
    n
}

test "an argument after a default that fails" {
    three_defaults(x = e(9701)) catch (_) {
        baml.panics.IndexOutOfBounds => 0
    };
    assert.equal(ended(9700), [1]);
    assert.equal(three_defaults(n = 1, x = e(9702)), 1);
    assert.equal(ended(9700).length(), 3);
}

test "the errors of two tasks" {
    {
        scope {
            spawn { fail_with(9801); };
            spawn { fail_with(9802); };
        }
    } catch (x) {
        Bad => {}
    };
    assert.equal(ended(9800).length(), 2);
}
