
class TpcPoint {
    x: int,
    y: (int, int),
}

function tpc_pair() -> int {
    own (a, b) = (1, 2);
    a * 10 + b
}

function tpc_nested() -> int {
    own (a, (b, c)) = (1, (2, 3));
    a * 100 + b * 10 + c
}

function tpc_singleton() -> int {
    own (only,) = (7,);
    only
}

function tpc_else(pair: (int, int)) -> int {
    own (0, b) = pair else { return -1; };
    b
}

function tpc_while(pair: (int, int)?) -> int {
    while own (a, _) = pair {
        return a;
    }
    0
}

function tpc_for() -> int {
    own total = 0;
    for (own (a, b) in [(1, 2), (3, 4)]) {
        total += a * b;
    }
    total
}

function tpc_class() -> int {
    own TpcPoint { x: px, y: (a, b) } = TpcPoint { x: 1, y: (2, 3) };
    px + a + b
}

function tpc_list() -> int {
    own [first, second] = [8, 9] else { return 0; };
    first + second
}

test "own_destructures" {
    assert.equal(tpc_pair(), 12)
    assert.equal(tpc_nested(), 123)
    assert.equal(tpc_singleton(), 7)
    assert.equal(tpc_else((0, 6)), 6)
    assert.equal(tpc_else((1, 6)), -1)
    assert.equal(tpc_while((3, 4)), 3)
    assert.equal(tpc_while(null), 0)
    assert.equal(tpc_for(), 14)
    assert.equal(tpc_class(), 6)
    assert.equal(tpc_list(), 17)
}
