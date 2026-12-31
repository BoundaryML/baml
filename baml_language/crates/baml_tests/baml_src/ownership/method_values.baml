// ownership: checked
//
// A method that takes `mut self`, as a value.

class Counter {
    mut n: int,
    function add(mut self, by: int = 1) -> int {
        self.n += by;
        self.n
    }
    function make<T>(mut self, own x: T) -> T {
        self.n += 1;
        x
    }
}

interface Bumps {
    function bump(mut self) -> void throws never;
}

class K {
    mut n: int,
    implements Bumps {
        function bump(mut self) -> void throws never {
            self.n += 10;
        }
    }
}

function twice(mut c: Counter, f: (mut Counter) -> int throws never) -> int {
    f(mut c) + f(mut c)
}

test "values" {
    own c = Counter { n: 0 };
    own f = Counter.add;
    assert.equal(f(mut c), 1);
    assert.equal(f(mut c, by = 5), 6);
    assert.equal(Counter.add(mut c), 7);
    own g = Counter.make<string>;
    assert.equal(g(mut c, "a"), "a");
    assert.equal(c.n, 8);
    own k = K { n: 0 };
    own b = K.bump;
    b(mut k);
    assert.equal(k.n, 10);
    assert.equal(twice(mut c, (mut c: Counter) -> int { c.add() }), 19);
}
