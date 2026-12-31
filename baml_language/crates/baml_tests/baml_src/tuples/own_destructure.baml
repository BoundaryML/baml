
class TpcPoint {
    x: int,
    y: (int, int),
}

function tpc_own_pair() -> int {
    own (a, b) = (1, 2);
    a * 10 + b
}

function tpc_own_nested() -> int {
    own (a, (b, c)) = (1, (2, 3));
    a * 100 + b * 10 + c
}

function tpc_own_singleton() -> int {
    own (only,) = (7,);
    only
}

function tpc_own_mixes() -> int {
    own (a, b) = (4, 5);
    a * 10 + b
}

function tpc_own_else(pair: (int, int)) -> int {
    own (0, b) = pair else { return -1; };
    b
}

function tpc_while_own(pair: (int, int)?) -> int {
    while own (a, _) = pair {
        return a;
    }
    0
}

function tpc_for_own() -> int {
    own total = 0;
    for (own (a, b) in [(1, 2), (3, 4)]) {
        total += a * b;
    }
    total
}

function tpc_own_class() -> int {
    own TpcPoint { x: px, y: (a, b) } = TpcPoint { x: 1, y: (2, 3) };
    px + a + b
}

function tpc_own_list() -> int {
    own [first, second] = [8, 9] else { return 0; };
    first + second
}

test "own_destructuring" {
    assert.equal(tpc_own_pair(), 12)
    assert.equal(tpc_own_nested(), 123)
    assert.equal(tpc_own_singleton(), 7)
    assert.equal(tpc_own_mixes(), 45)
    assert.equal(tpc_own_else((0, 6)), 6)
    assert.equal(tpc_own_else((1, 6)), -1)
    assert.equal(tpc_while_own((3, 4)), 3)
    assert.equal(tpc_while_own(null), 0)
    assert.equal(tpc_for_own(), 14)
    assert.equal(tpc_own_class(), 6)
    assert.equal(tpc_own_list(), 17)
}
