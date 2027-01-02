
class TpcPoint {
    x: int,
    y: (int, int),
}

function tpc_const_pair() -> int {
    own (own a, own b) = (1, 2);
    a * 10 + b
}

function tpc_const_nested() -> int {
    own (own a, (own b, own c)) = (1, (2, 3));
    a * 100 + b * 10 + c
}

function tpc_const_singleton() -> int {
    own (own only,) = (7,);
    only
}

function tpc_let_mixes() -> int {
    own (own a, own b) = (4, 5);
    a * 10 + b
}

function tpc_const_else(pair: (int, int)) -> int {
    borrow (0, borrow b) = pair else { return -1; };
    b
}

function tpc_while_const(pair: (int, int)?) -> int {
    while borrow (borrow a, _) = pair {
        return a;
    }
    0
}

function tpc_for_const() -> int {
    own total = 0;
    for (borrow (borrow a, borrow b) in [(1, 2), (3, 4)]) {
        total += a * b;
    }
    total
}

function tpc_const_class() -> int {
    own TpcPoint { x: own px, y: (own a, own b) } = TpcPoint { x: 1, y: (2, 3) };
    px + a + b
}

function tpc_const_list() -> int {
    own [own first, own second] = [8, 9] else { return 0; };
    first + second
}

test "const_destructuring_matches_let" {
    assert.equal(tpc_const_pair(), 12)
    assert.equal(tpc_const_nested(), 123)
    assert.equal(tpc_const_singleton(), 7)
    assert.equal(tpc_let_mixes(), 45)
    assert.equal(tpc_const_else((0, 6)), 6)
    assert.equal(tpc_const_else((1, 6)), -1)
    assert.equal(tpc_while_const((3, 4)), 3)
    assert.equal(tpc_while_const(null), 0)
    assert.equal(tpc_for_const(), 14)
    assert.equal(tpc_const_class(), 6)
    assert.equal(tpc_const_list(), 17)
}
