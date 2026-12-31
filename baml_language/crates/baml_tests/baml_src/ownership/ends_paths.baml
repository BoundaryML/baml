// ownership: checked
//
// Values that are made, given away or replaced on some paths only.

class C {
    id: int,

    function same(own self) -> C {
        self
    }

    function twice(self) -> int {
        self.id * 2
    }

    implements baml.Drop {
        function drop(last self) -> void throws never {
            note(self.id);
        }
    }
}

class Holder {
    mut c: C,
    mut maybe: C?,
}

class Wrong {
    message: string,
}

function c(id: int) -> C {
    C { id: id }
}

function wrong() -> C throws Wrong {
    throw Wrong { message: "wrong" };
}

function peek(c: C) -> int {
    c.id
}

function eat(own c: C) -> void {}

function set<T>(mut slot: T, own value: T) -> void {
    slot = value;
}

function choose(id: int, first: bool) -> int[] {
    own x = c(id + 1);
    {
        own y = if (first) { x } else { c(id + 2) };
        assert.equal(ended(id), []);
    }
    note(id + 3);
    ended(id)
}

test "one branch gives a name away, the other makes a value" {
    assert.equal(choose(7000, true), [1, 3]);
    assert.equal(ended(7000), [1, 3]);
    assert.equal(choose(7100, false), [2, 3]);
    assert.equal(ended(7100), [2, 3, 1]);
}

function pick(id: int, n: int) -> C {
    own x = c(id + 1);
    match (n) {
        0 => x,
        1 => {
            return c(id + 2);
        },
        _ => c(id + 3),
    }
}

test "the arms of a match" {
    eat(pick(7200, 0));
    assert.equal(ended(7200), [1]);
    eat(pick(7210, 1));
    assert.equal(ended(7200), [1, 11, 12]);
    eat(pick(7220, 2));
    assert.equal(ended(7200), [1, 11, 12, 21, 23]);
}

test "a loop that gives a name away once" {
    own x = c(7301);
    for (own i in [1, 2, 3]) {
        if (i == 2) {
            eat(own x);
            break;
        }
        assert.equal(ended(7300), []);
    }
    assert.equal(ended(7300), [1]);
}

test "a value from a catch" {
    {
        own x = wrong() catch (e) {
            Wrong => c(7401),
        };
        assert.equal(ended(7400), []);
    }
    assert.equal(ended(7400), [1]);
    {
        borrow x = c(7402) catch (e) {
            _ => c(7403),
        };
        assert.equal(x.id, 7402);
        assert.equal(ended(7400), [1]);
    }
    assert.equal(ended(7400), [1, 2]);
}

test "an optional" {
    own h = Holder {
        c: c(7501),
        maybe: null,
    };
    h.maybe = c(7502);
    assert.equal(ended(7500), []);
    h.maybe = null;
    assert.equal(ended(7500), [2]);
    h.maybe = c(7503);
    assert.equal(ended(7500), [2]);
    assert.equal(h.maybe?.twice(), 15006);
    own none: C? = null;
    drop none;
    drop h;
    assert.equal(ended(7500), [2, 1, 3]);
}

test "a chain of calls" {
    assert.equal(c(7601).same().same().twice(), 15202);
    assert.equal(ended(7600), [1]);
    own x = c(7602).same();
    assert.equal(ended(7600), [1]);
    own text = `${peek(c(7603))} and ${x.id}`;
    assert.equal(text, "7603 and 7602");
    assert.equal(ended(7600), [1, 3]);
}

test "only the side that runs" {
    own yes = true;
    if (yes || peek(c(7701)) == 0) {
        note(7702);
    }
    assert.equal(ended(7700), [2]);
    if (yes && peek(c(7703)) == 7703) {
        note(7704);
    }
    assert.equal(ended(7700).length(), 3);
}

test "a slot that gets a new value" {
    own h = Holder {
        c: c(7801),
        maybe: c(7802),
    };
    set(mut h.c, c(7803));
    assert.equal(ended(7800), [1]);
    own xs = [c(7804)];
    set(mut xs[0], c(7805));
    assert.equal(ended(7800), [1, 4]);
    own x = c(7806);
    set(mut x, c(7807));
    assert.equal(ended(7800), [1, 4, 6]);
    drop x;
    assert.equal(ended(7800), [1, 4, 6, 7]);
}

test "a closure that changes a name" {
    own x = c(7901);
    {
        borrow mut change = (id: int) -> void |mut x| {
            x = c(id);
        };
        change(7902);
        assert.equal(ended(7900), [1]);
        change(7903);
        assert.equal(ended(7900), [1, 2]);
    }
    assert.equal(x.id, 7903);
    drop x;
    assert.equal(ended(7900), [1, 2, 3]);
}

test "a while loop that takes" {
    own xs = [c(8001), c(8002), c(8003)];
    while (own x: C = xs.pop()) {
        if (x.id == 8002) {
            break;
        }
    }
    assert.equal(ended(8000), [3, 2]);
    drop xs;
    assert.equal(ended(8000), [3, 2, 1]);
}

function gives_or_throws(id: int, fails: bool) -> int throws Wrong {
    own x = c(id + 1);
    own y = c(id + 2);
    eat(own x);
    if (fails) {
        throw Wrong { message: "after x" };
    }
    eat(own y);
    note(id + 3);
    0
}

test "an error after something was given away" {
    gives_or_throws(8100, true) catch (e) {
        Wrong => 1,
    };
    assert.equal(ended(8100), [1, 2]);
    gives_or_throws(8110, false) catch (e) {
        Wrong => 1,
    };
    assert.equal(ended(8100), [1, 2, 11, 12, 13]);
}

function countdown(own c: C, n: int) -> int {
    if (n == 0) {
        return c.id;
    }
    countdown(own c, n - 1)
}

test "a value handed down a recursion" {
    assert.equal(countdown(c(8201), 50), 8201);
    assert.equal(ended(8200), [1]);
}

test "a list built in a loop" {
    own xs: C[] = [];
    for (own i in [1, 2, 3]) {
        own x = c(8300 + i);
        if (i != 2) {
            xs.push(own x);
        }
    }
    assert.equal(ended(8300), [2]);
    drop xs;
    assert.equal(ended(8300), [2, 1, 3]);
}
