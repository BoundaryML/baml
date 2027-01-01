// ownership: checked
//
// Loans from one of several places, from parts of what was replaced, and
// through `??`.

class Dial {
    mut at: int
    mut spare: int
    mut maybe: int?
}

class Panel {
    mut dial: Dial
}

function dial(at: int) -> Dial {
    Dial { at: at, spare: at + 1, maybe: at + 2 }
}

function add_ten(mut n: int) -> int {
    n += 10;
    n
}

// One of several places

function one_lent(mut a: int, mut b: int, first: bool) -> Item lends mut { mut a } {
    borrow mut x = if (first) { a } else { b };
    x = 5;
    lend item(37000)
}

function one_field_lent(mut a: Dial, mut b: Dial, first: bool) -> Item lends mut { mut a } {
    borrow mut x = if (first) { a.at } else { b.at };
    x = 5;
    lend item(37000)
}

function one_matched(mut a: int, mut b: int, first: bool) -> Item lends mut { mut a } {
    match (if (first) { a } else { b }) {
        borrow mut x => {
            x = 5;
            lend item(37000)
        }
    }
}

test "only one of the places stays lent" {
    own a = 1;
    own b = 2;
    {
        borrow _y = one_lent(mut a, mut b, false);
        assert.equal(b, 5);
        b = 9;
    }
    assert.equal([a, b], [1, 9]);
    {
        borrow _y = one_matched(mut a, mut b, false);
        assert.equal(b, 5);
        b = 8;
    }
    assert.equal([a, b], [1, 8]);
    {
        borrow _y = one_lent(mut a, mut b, true);
    }
    assert.equal([a, b], [5, 8]);
}

test "only one of the fields stays lent" {
    own a = dial(1);
    own b = dial(2);
    {
        borrow _y = one_field_lent(mut a, mut b, false);
        assert.equal(b.at, 5);
        b.at = 9;
    }
    assert.equal([a.at, b.at], [1, 9]);
}

// A part of what was replaced

function replaces(mut d: Dial) -> int lends mut { mut d.at } {
    d = Dial { at: 5, spare: 7, maybe: null };
    defer {
        d.at *= 2;
    }
    lend d.at
}

function replaces_inside(mut p: Panel) -> int lends mut { mut p.dial.at } {
    p.dial = Dial { at: 5, spare: 7, maybe: null };
    lend p.dial.at
}

function passes_on(mut d: Dial) -> int lends mut { mut d.at } {
    lend replaces(mut d)
}

test "a part of a new value stays lent" {
    own d = dial(1);
    {
        borrow mut y = replaces(mut d);
        assert.equal(d.spare, 7);
        d.spare = 9;
        y = 6;
    }
    assert.equal([d.at, d.spare], [12, 9]);
    own e = dial(1);
    {
        borrow mut y = passes_on(mut e);
        assert.equal(e.spare, 7);
        e.spare = 9;
        y = 6;
    }
    assert.equal([e.at, e.spare], [12, 9]);
    own p = Panel { dial: dial(1) };
    {
        borrow mut y = replaces_inside(mut p);
        assert.equal(p.dial.spare, 7);
        p.dial.spare = 9;
        y = 6;
    }
    assert.equal([p.dial.at, p.dial.spare], [6, 9]);
}

// `??`

function maybe(mut d: Dial, n: int) -> int? lends mut { mut d } {
    defer {
        note(n + d.at);
    }
    lend d.maybe
}

test "`??` lends the side that has the value" {
    own d = dial(1);
    {
        borrow mut x = d.maybe ?? d.at;
        x = 5;
    }
    assert.equal([d.at, d.maybe ?? 0], [1, 5]);
    d.maybe = null;
    {
        borrow mut x = d.maybe ?? d.at;
        x = 6;
    }
    assert.equal([d.at, d.maybe ?? 0], [6, 0]);
    d.maybe = 1;
    {
        borrow mut x = maybe(mut d, 37100) ?? 3;
        x = 8;
    }
    assert.equal([d.at, d.maybe ?? 0], [6, 8]);
    assert.equal(ended(37100), [6]);
}

// A part of what has no name

function whole(mut d: Dial, n: int) -> Dial lends mut { mut d } {
    defer {
        note(n + d.at);
    }
    lend d
}

function seen_dial(d: Dial) -> Dial lends { d } {
    lend d
}

function read_out(d: Dial) -> int {
    seen_dial(d).at
}

function returned(d: Dial) -> int {
    return seen_dial(d).at;
}

test "a number in a loan is lent for change" {
    own d = dial(1);
    add_ten(mut whole(mut d, 37200).at);
    assert.equal(d.at, 11);
    assert.equal(ended(37200), [11]);
    own m = baml.Mutex.new(dial(1));
    match (m.lock().at) {
        borrow mut at => {
            at = 4;
        }
    }
    assert.equal(m.lock().at, 4);
    add_ten(mut m.lock().at);
    assert.equal(m.lock().at, 14);
}

test "a number in a loan that only looks is copied" {
    own d = dial(1);
    own at = seen_dial(d).at;
    assert.equal([at, read_out(d), returned(d)], [1, 1, 1]);
}

// A cancel

class Slow {
    id: int

    implements baml.Drop {
        function drop(last self) -> void throws never {
            note(self.id);
            rest(20);
            note(self.id + 1);
        }
    }
}

test "a cancel doesn't interrupt a `drop`, however it is called" {
    scope {
        own called = spawn {
            own s = Slow { id: 37301 };
            s.drop();
        };
        own written = spawn {
            own s = Slow { id: 37311 };
            drop s;
        };
        rest(5);
        called.cancel();
        written.cancel();
    }
    own both = ended(37300);
    both.sort();
    assert.equal(both, [1, 2, 11, 12]);
}
