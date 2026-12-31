// ownership: checked
//
// What a function or a borrow assigns to something lent for change reaches the
// place it was lent from, however the call or the block ends.

class Point {
    mut x: int
    mut y: int
}

class Line {
    mut from: Point
    mut names: string[]
    mut counts: map<string, int>
}

interface HasTotal {
    mut total: int
}

class Bill {
    mut total: int

    implements HasTotal {}
}

class Failed {
    message: string
}

function line() -> Line {
    Line { from: Point { x: 1, y: 2 }, names: ["a", "b"], counts: { "a": 1 } }
}

function add_one(mut n: int) -> void {
    n += 1;
}

function add_then_throw(mut n: int) -> void throws Failed {
    n += 1;
    throw Failed { message: `at ${n}` };
}

function move_to_origin(mut p: Point) -> void {
    p = Point { x: 0, y: 0 };
}

function swap(mut a: int, mut b: int) -> void {
    own kept = a;
    a = b;
    b = kept;
}

function put<T>(mut slot: T, own value: T) -> void {
    slot = value;
}

function add_twice(mut n: int) -> int {
    add_one(mut n);
    add_one(mut n);
    n
}

test "a mut parameter assigns to the caller's name" {
    own n = 1;
    add_one(mut n);
    assert.equal(n, 2);
    assert.equal(add_twice(mut n), 4);
    assert.equal(n, 4);
    assert.equal((binding_lifetime n).level, reflect.BindingLevel.Owns);
}

test "a mut parameter assigns to a field, an element and an entry" {
    own l = line();
    add_one(mut l.from.x);
    move_to_origin(mut l.from);
    assert.equal(l.from.y, 0);
    own at = 1;
    put(mut l.names[at], "z");
    assert.equal(l.names, ["a", "z"]);
    add_one(mut l.counts["a"]);
    assert.equal(l.counts["a"], 2);
}

test "two places in one call" {
    own a = 1;
    own b = 2;
    swap(mut a, mut b);
    assert.equal([a, b], [2, 1]);
    own l = line();
    swap(mut l.from.x, mut l.from.y);
    assert.equal([l.from.x, l.from.y], [2, 1]);
}

test "what a function assigned stays when it throws" {
    own n = 1;
    own message = {
        add_then_throw(mut n);
        ""
    } catch (e) {
        Failed => e.message
    };
    assert.equal(message, "at 2");
    assert.equal(n, 2);
}

test "the result is stored after the places" {
    own n = 1;
    n = add_twice(mut n) * 10;
    assert.equal(n, 30);
}

test "a mut parameter of an interface field" {
    own bill: HasTotal = Bill { total: 5 };
    add_one(mut bill.total);
    assert.equal(bill.total, 6);
    {
        borrow mut total = bill.total;
        total = 20;
    }
    assert.equal(bill.total, 20);
}

test "a mut parameter given a new value" {
    add_one(5);
}

test "borrow mut assigns to its place when its block ends" {
    own l = line();
    {
        borrow mut p = l.from;
        assert.equal((binding_lifetime p).level, reflect.BindingLevel.BorrowMut);
        assert.equal((binding_lifetime p).depends_on, ["l.from"]);
        assert.equal((binding_lifetime l.from).level, reflect.BindingLevel.Blocked);
        p = Point { x: 7, y: 8 };
        p.y += 1;
    }
    assert.equal([l.from.x, l.from.y], [7, 9]);
}

test "drop ends a borrow before its block does" {
    own l = line();
    borrow mut x = l.from.x;
    x = 10;
    drop x;
    assert.equal(l.from.x, 10);
    l.from.x = 11;
    assert.equal(l.from.x, 11);
}

function drops_sometimes(early: bool) -> int {
    own n = 1;
    {
        borrow mut m = n;
        m = 2;
        if (early) {
            drop m;
            n = 3;
        }
    }
    n
}

test "a borrow dropped on one path only" {
    assert.equal(drops_sometimes(true), 3);
    assert.equal(drops_sometimes(false), 2);
}

test "borrows inside borrows end last one first" {
    own l = line();
    {
        borrow mut p = l.from;
        borrow mut x = p.x;
        x += 1;
        drop x;
        p.x += 1;
        borrow mut again = p.x;
        add_one(mut again);
    }
    assert.equal(l.from.x, 4);
}

test "the index of a borrow runs once" {
    own names = ["a", "b", "c"];
    own calls = 0;
    borrow mut at = () -> |mut calls| {
        calls += 1;
        calls
    };
    {
        borrow mut name = names[at()];
        name = name + "!";
    }
    drop at;
    assert.equal(names, ["a", "b!", "c"]);
    assert.equal(calls, 1);
}

test "the index of a borrow is read when it starts" {
    own names = ["a", "b"];
    own i = 0;
    {
        borrow mut name = names[i];
        i = 1;
        name = "z";
    }
    assert.equal(names, ["z", "b"]);
}

function leaves_by_return(mut l: Line) -> int {
    borrow mut x = l.from.x;
    x = 5;
    return x + 1;
}

function leaves_by_throw(mut l: Line) -> void throws Failed {
    borrow mut x = l.from.x;
    x = 6;
    throw Failed { message: "no" };
}

test "a borrow ends however its block is left" {
    own l = line();
    assert.equal(leaves_by_return(mut l), 6);
    assert.equal(l.from.x, 5);
    leaves_by_throw(mut l) catch (e) {
        Failed => {}
    };
    assert.equal(l.from.x, 6);
    for (borrow n in [1, 2, 3]) {
        borrow mut x = l.from.x;
        x += n;
        if (n == 1) {
            continue;
        }
        break;
    }
    assert.equal(l.from.x, 9);
}

test "a closure assigns to what it lists" {
    own n = 1;
    {
        borrow mut add = (by: int) -> |mut n| {
            n += by;
        };
        add(2);
        add(3);
    }
    assert.equal(n, 6);
}

test "a closure's mut parameter" {
    own double = (mut n: int) -> {
        n = n * 2;
    };
    own n = 4;
    double(mut n);
    assert.equal(n, 8);
}

function by_closure(mut n: int) -> void {
    borrow mut add = () -> |mut n| {
        n += 1;
    };
    add();
    add();
}

test "a closure changes a mut parameter it captured" {
    own n = 1;
    by_closure(mut n);
    assert.equal(n, 3);
}
