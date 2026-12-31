// ownership: checked
//
// An object's `drop` runs where its owner ends, whichever way that is reached.

class A {
    id: int,

    implements baml.Drop {
        function drop(last self) -> void throws never {
            note(self.id);
        }
    }
}

class Two {
    mut first: A,
    mut second: A,
}

class Out {
    id: int,
    first: A,
    second: A,

    implements baml.Drop {
        function drop(last self) -> void throws never {
            note(self.id);
        }
    }
}

class Deep {
    mut one: Out,
    two: A,
}

class Boom {
    message: string,
}

interface Labelled {
    function name(self) -> string throws never;
}

class Tag {
    id: int,

    implements Labelled {
        function name(self) -> string throws never {
            "tag"
        }
    }
    implements baml.Drop {
        function drop(last self) -> void throws never {
            note(self.id);
        }
    }
}

function a(id: int) -> A {
    A { id: id }
}

function out(id: int) -> Out {
    Out {
        id: id,
        second: a(id + 2),
        first: a(id + 1),
    }
}

function boom() -> A throws Boom {
    throw Boom { message: "boom" };
}

function look(a: A) -> int {
    a.id
}

function look_and_throw(a: A) -> void throws Boom {
    throw Boom { message: "looked" };
}

function keep(own a: A) -> int {
    a.id
}

function pass_on(own a: A) -> A {
    a
}

function pair(own first: A, own second: A) -> Two {
    Two {
        first: first,
        second: second,
    }
}

function replace(mut a: A, own other: A) -> void {
    a = other;
}

function consume<T>(own value: T) -> void {}

test "names end with their block, the last one first" {
    {
        own x = a(1001);
        defer {
            note(1002);
        }
        own y = a(1003);
        assert.equal(ended(1000), []);
    }
    assert.equal(ended(1000), [3, 2, 1]);
}

test "an object, then its fields as its class declares them" {
    own o = out(1100);
    drop o;
    assert.equal(ended(1100), [0, 1, 2]);
}

test "an object whose class has no drop" {
    {
        own o = Two {
            second: a(1202),
            first: a(1201),
        };
    }
    assert.equal(ended(1200), [1, 2]);
}

test "objects in objects" {
    own d = Deep {
        two: a(1304),
        one: out(1301),
    };
    drop d;
    assert.equal(ended(1300), [1, 2, 3, 4]);
}

test "a new value ends the old one" {
    own x = a(1401);
    x = a(1402);
    assert.equal(ended(1400), [1]);
    own two = Two {
        first: a(1403),
        second: a(1404),
    };
    two.second = a(1405);
    assert.equal(ended(1400), [1, 4]);
    own xs = [a(1406), a(1407)];
    xs[1] = a(1408);
    assert.equal(ended(1400), [1, 4, 7]);
    own by_name = { "a": a(1409) };
    by_name["b"] = a(1410);
    assert.equal(ended(1400), [1, 4, 7]);
    by_name["a"] = a(1411);
    assert.equal(ended(1400), [1, 4, 7, 9]);
}

test "a new value through a borrow" {
    own two = Two {
        first: a(1501),
        second: a(1502),
    };
    {
        borrow mut first = two.first;
        first = a(1503);
        assert.equal(ended(1500), [1]);
    }
    replace(mut two.first, a(1504));
    assert.equal(ended(1500), [1, 3]);
    drop two;
    assert.equal(ended(1500), [1, 3, 4, 2]);
}

test "called as a method" {
    own o = out(1600);
    o.drop();
    assert.equal(ended(1600), [0, 1, 2]);
    a(1605).drop();
    assert.equal(ended(1600), [0, 1, 2, 5]);
}

function drops_on_some_path(id: int, early: bool) -> int[] {
    own x = a(id + 1);
    if (early) {
        x.drop();
    }
    ended(id)
}

test "ended on one path only" {
    assert.equal(drops_on_some_path(1700, true), [1]);
    assert.equal(ended(1700), [1]);
    assert.equal(drops_on_some_path(1800, false), []);
    assert.equal(ended(1800), [1]);
}

test "given away, it ends with its new owner" {
    own x = a(1901);
    assert.equal(keep(own x), 1901);
    assert.equal(ended(1900), [1]);
    own y = pass_on(a(1902));
    assert.equal(ended(1900), [1]);
    {
        own z = y;
    }
    assert.equal(ended(1900), [1, 2]);
    own two = pair(a(1903), a(1904));
    assert.equal(ended(1900), [1, 2]);
    drop two;
    assert.equal(ended(1900), [1, 2, 3, 4]);
}

test "a value nobody named ends with its statement" {
    [a(2001), a(2002)];
    assert.equal(ended(2000), [1, 2]);
    assert.equal(look(a(2003)), 2003);
    assert.equal(ended(2000), [1, 2, 3]);
    own sum = look(a(2004)) + look(a(2005));
    assert.equal(sum, 4009);
    assert.equal(ended(2000), [1, 2, 3, 5, 4]);
}

test "a value nobody named ends when its statement throws" {
    {
        own q = a(2102);
        look_and_throw(a(2101));
    } catch (e) {
        Boom => {},
    };
    assert.equal(ended(2100), [1, 2]);
}

test "what was made for a call that never ran" {
    {
        own q = a(2203);
        own x = a(2202);
        own two = pair(own x, boom());
        drop two;
    } catch (e) {
        Boom => {},
    };
    assert.equal(ended(2200), [2, 3]);
    {
        own two = Two {
            first: a(2204),
            second: boom(),
        };
        drop two;
    } catch (e) {
        Boom => {},
    };
    assert.equal(ended(2200), [2, 3, 4]);
    {
        own xs = [a(2205), a(2206), boom()];
        drop xs;
    } catch (e) {
        Boom => {},
    };
    assert.equal(ended(2200), [2, 3, 4, 6, 5]);
}

test "a borrow keeps a value alive" {
    {
        borrow x = a(2301);
        assert.equal(x.id, 2301);
        assert.equal(ended(2300), []);
    }
    assert.equal(ended(2300), [1]);
    borrow o = Two {
        second: a(2303),
        first: a(2302),
    };
    drop o;
    assert.equal(ended(2300), [1, 2, 3]);
}

test "a view ends what it owns, not what it borrows" {
    own mine = a(2401);
    {
        borrow view = Two {
            first: mine,
            second: a(2402),
        };
        assert.equal(view.first.id, 2401);
    }
    assert.equal(ended(2400), [2]);
    borrow view = Two {
        first: a(2403),
        second: mine,
    };
    drop view;
    assert.equal(ended(2400), [2, 3]);
    drop mine;
    assert.equal(ended(2400), [2, 3, 1]);
}

test "a borrow of one of two values" {
    own mine = a(2501);
    for (own first in [true, false]) {
        borrow x = if (first) { a(2502) } else { mine };
        assert.equal(x.id, if (first) { 2502 } else { 2501 });
    }
    assert.equal(ended(2500), [2]);
}

test "a value handed out of a block" {
    {
        borrow x = {
            borrow y = a(2601);
            y
        };
        assert.equal(ended(2600), []);
        assert.equal(x.id, 2601);
    }
    assert.equal(ended(2600), [1]);
    look({
        own z = a(2602);
        z
    });
    assert.equal(ended(2600), [1, 2]);
}

test "each pass of a loop ends what it made" {
    own i = 0;
    while (look(a(2700 + i)) < 2702) {
        own x = a(2710 + i);
        i += 1;
        if (i == 1) {
            continue;
        }
        look(a(2720 + i));
    }
    assert.equal(ended(2700), [10, 0, 22, 11, 1, 2]);
}

function leaves_early(id: int) -> int {
    own x = a(id + 1);
    for (own i in [1, 2, 3]) {
        own y = a(id + 10 + i);
        if (i == 2) {
            return look(a(id + 20));
        }
    }
    0
}

test "leaving through several blocks" {
    assert.equal(leaves_early(2800), 2820);
    assert.equal(ended(2800), [11, 20, 12, 1]);
}

test "what is behind an interface, unknown or a type parameter" {
    {
        own x: Labelled = Tag { id: 2901 };
        assert.equal(x.name(), "tag");
    }
    assert.equal(ended(2900), [1]);
    {
        own x: unknown = [a(2902)];
    }
    assert.equal(ended(2900), [1, 2]);
    consume(a(2903));
    consume("text");
    consume([a(2904)]);
    assert.equal(ended(2900), [1, 2, 3, 4]);
}

test "a match on a value nobody named" {
    match (a(3001)) {
        borrow A { id } => assert.equal(id, 3001),
    }
    assert.equal(ended(3000), [1]);
    match (a(3002)) {
        own x: A => {
            assert.equal(ended(3000), [1]);
            note(3003);
        },
    }
    assert.equal(ended(3000), [1, 3, 2]);
}

test "binding_lifetime agrees" {
    own x = a(3101);
    assert.equal((binding_lifetime x).level, reflect.BindingLevel.Owns);
    if (x.id == 0) {
        drop x;
    } else {
        assert.equal((binding_lifetime x).level, reflect.BindingLevel.Owns);
        keep(own x);
        assert.equal(
            (binding_lifetime x).level,
            reflect.BindingLevel.DoesNotExist,
        );
    }
    assert.equal(
        (binding_lifetime x).level,
        reflect.BindingLevel.DoesNotExist,
    );
    assert.equal(ended(3100), [1]);
}

function throws_after_giving(id: int) -> void throws Boom {
    own x = a(id + 1);
    own y = a(id + 2);
    defer {
        keep_for_later(own x);
    }
    throw Boom { message: "after" };
}

test "a defer gives a value away" {
    throws_after_giving(3200) catch (e) {
        Boom => {},
    };
    assert.equal(ended(3200), [2]);
    assert.equal(kept_ids(), [3201]);
}

function name_of(own e: Failure) -> int {
    e.a.id
}

class Failure {
    a: A,
}

function fail(id: int) -> void throws Failure {
    throw Failure { a: a(id) };
}

test "a caught error ends with its arm" {
    fail(3301) catch (e) {
        Failure => assert.equal(ended(3300), []),
    };
    assert.equal(ended(3300), [1]);
    fail(3302) catch (_) {
        own f: Failure => {
            assert.equal(name_of(own f), 3302);
            assert.equal(ended(3300), [1, 2]);
        },
    };
    {
        fail(3303) catch (e) {
            Failure => throw e,
        };
    } catch (e) {
        Failure => assert.equal(ended(3300), [1, 2]),
    };
    assert.equal(ended(3300), [1, 2, 3]);
}
