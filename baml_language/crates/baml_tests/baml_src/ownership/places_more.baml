// ownership: checked
//
// Lending for change through generics, interfaces, closures and optional
// values, and what else happens in the same call.

class Pair<T> {
    mut left: T
    mut right: T
}

class Shop {
    mut open: bool
    mut stock: int?
    mut tags: string[][]
}

interface Meter {
    function read_into(self, mut out: int) -> bool throws never;
}

class Fixed {
    at: int

    implements Meter {
        function read_into(self, mut out: int) -> bool throws never {
            out = self.at;
            true
        }
    }
}

class Doubling {
    implements Meter {
        function read_into(self, mut out: int) -> bool throws never {
            out = out * 2;
            false
        }
    }
}

class Broken {
    message: string
}

function exchange<T extends baml.Clone>(mut a: T, mut b: T) -> void {
    own kept: T[] = [];
    copy_into(mut kept, a);
    a = b.clone();
    b = kept[0].clone();
}

function copy_into<T extends baml.Clone>(mut kept: T[], value: T) -> void {
    kept.push(value.clone());
}

function read(meter: Meter, mut out: int) -> bool {
    meter.read_into(mut out)
}

test "generic parameters" {
    own a = 1;
    own b = 2;
    exchange(mut a, mut b);
    assert.equal([a, b], [2, 1]);
    own pair = Pair { left: "l", right: "r" };
    exchange(mut pair.left, mut pair.right);
    assert.equal([pair.left, pair.right], ["r", "l"]);
}

test "a method picked at run time" {
    own n = 3;
    assert.equal(read(Fixed { at: 7 }, mut n), true);
    assert.equal(n, 7);
    assert.equal(read(Doubling {}, mut n), false);
    assert.equal(n, 14);
    for (borrow meter in [Fixed { at: 1 }, Doubling {}]) {
        meter.read_into(mut n);
    }
    assert.equal(n, 2);
}

function apply(change: (mut int) -> void, mut n: int) -> void {
    change(mut n);
    change(mut n);
}

test "a function value with a mut parameter" {
    own n = 1;
    apply((mut n) -> { n = n * 3; }, mut n);
    assert.equal(n, 9);
}

function restock(mut stock: int?) -> void {
    if (stock == null) {
        stock = 1;
    } else {
        stock = null;
    }
}

test "an optional value" {
    own shop = Shop { open: false, stock: null, tags: [["a"], []] };
    restock(mut shop.stock);
    assert.equal(shop.stock, 1);
    restock(mut shop.stock);
    assert.equal(shop.stock, null);
    {
        borrow mut stock = shop.stock;
        stock = 4;
    }
    assert.equal(shop.stock, 4);
}

function add_tag(mut tags: string[], tag: string) -> void {
    tags.push(tag);
    tags = [tag, ...tags];
}

test "an element of an element" {
    own shop = Shop { open: true, stock: 1, tags: [["a"], []] };
    add_tag(mut shop.tags[0], "b");
    assert.equal(shop.tags, [["b", "a", "b"], []]);
    add_tag(mut shop.tags[1], "c");
    assert.equal(shop.tags[1], ["c", "c"]);
}

function count(mut calls: string[], what: string, value: int) -> int {
    calls.push(what);
    value
}

function take(a: int, mut b: int, c: int) -> int {
    b += a * 10 + c;
    b
}

test "the arguments of a call run in order" {
    own calls: string[] = [];
    own numbers = [0, 0, 0];
    own got = take(count(mut calls, "a", 1), mut numbers[count(mut calls, "b", 2)], count(mut calls, "c", 3));
    assert.equal(calls, ["a", "b", "c"]);
    assert.equal(numbers, [0, 0, 13]);
    assert.equal(got, 13);
}

function nested(mut n: int) -> int throws Broken {
    n += 1;
    if (n > 3) {
        throw Broken { message: "deep" };
    }
    nested(mut n)
}

test "every call on the way out of an error puts its place back" {
    own n = 0;
    own message = {
        nested(mut n);
        "none"
    } catch (e) {
        Broken => e.message
    };
    assert.equal(message, "deep");
    assert.equal(n, 4);
}

test "a call whose result nobody uses, in a loop" {
    own n = 0;
    for (borrow i in [1, 2, 3, 4]) {
        if (i == 3) {
            continue;
        }
        take(0, mut n, i);
    }
    assert.equal(n, 7);
}

test "a defer sees what a later borrow assigned" {
    own seen: int[] = [];
    own n = 1;
    {
        defer {
            seen.push(n);
        }
        borrow mut m = n;
        m = 5;
    }
    assert.equal(seen, [5]);
}

function if_else(which: bool) -> int[] {
    own a = 1;
    own b = 2;
    {
        borrow mut picked = if (which) { a } else { b };
        picked = 10;
    }
    [a, b]
}

test "a borrow of one of two places" {
    assert.equal(if_else(true), [10, 2]);
    assert.equal(if_else(false), [1, 10]);
}

function narrowed(mut value: int | string) -> string {
    if (value is int) {
        value = `n${value + 1}`;
    }
    value
}

test "a mut parameter narrows like any name" {
    own value: int | string = 4;
    assert.equal(narrowed(mut value), "n5");
    assert.equal(value, "n5");
}

test "a field of a captured mut parameter" {
    own pair = Pair { left: 1, right: 2 };
    bump_both(mut pair);
    assert.equal([pair.left, pair.right], [2, 3]);
}

function bump_both(mut pair: Pair<int>) -> void {
    borrow mut bump = () -> |mut pair| {
        pair.left += 1;
        pair = Pair { left: pair.left, right: pair.right + 1 };
    };
    bump();
}
