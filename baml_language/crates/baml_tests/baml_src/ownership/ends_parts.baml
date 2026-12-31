// ownership: checked
//
// What is left of a value that was taken apart ends, and so does a value or an
// error that got lost on its way.

class B {
    id: int,

    implements baml.Drop {
        function drop(last self) -> void throws never {
            note(self.id);
        }
    }
}

class Both {
    first: B,
    second: B,
}

class Oops {
    b: B,
}

function b(id: int) -> B {
    B { id: id }
}

function both(id: int) -> Both {
    Both {
        first: b(id + 1),
        second: b(id + 2),
    }
}

function oops(id: int) -> void throws Oops {
    throw Oops { b: b(id) };
}

function look_at(b: B) -> int {
    b.id
}

test "the rest of a list, after a break" {
    own xs = [b(5001), b(5002), b(5003)];
    for (own x in xs) {
        break;
    }
    assert.equal(ended(5000), [1, 2, 3]);
}

function returns_from_loop(own xs: B[]) -> void {
    own q = b(5104);
    for (own x in xs) {
        if (x.id > 5101) {
            return;
        }
    }
}

test "the rest of a list, after a return" {
    returns_from_loop([b(5101), b(5102), b(5103)]);
    assert.equal(ended(5100), [1, 2, 3, 4]);
}

test "the rest of a list, after a throw" {
    {
        own q = b(5204);
        for (own x in [b(5201), b(5202)]) {
            oops(5205);
        }
    } catch (e) {
        Oops => assert.equal(ended(5200), [1, 2, 4]),
    };
    assert.equal(ended(5200), [1, 2, 4, 5]);
}

test "a whole list, and a map" {
    for (own x in [b(5301), b(5302)]) {
        look_at(x);
    }
    assert.equal(ended(5300), [1, 2]);
    own kept: B[] = [];
    for (own x in [b(5303), b(5304)]) {
        kept.push(own x);
    }
    assert.equal(ended(5300), [1, 2]);
    drop kept;
    assert.equal(ended(5300), [1, 2, 3, 4]);
    for (own entry in { "a": b(5305), "b": b(5306) }) {
        break;
    }
    assert.equal(ended(5300), [1, 2, 3, 4, 5, 6]);
}

test "a loop that only looks" {
    own xs = [b(5401), b(5402)];
    for (borrow x in xs) {
        look_at(x);
    }
    assert.equal(ended(5400), []);
    for (borrow x in [b(5403)]) {
        look_at(x);
    }
    assert.equal(ended(5400), [3]);
}

test "what a list pattern skips" {
    match ([b(5501), b(5502), b(5503)]) {
        own [first, ..] => {
            assert.equal(ended(5500), [2, 3]);
            drop first;
        },
        _ => {},
    }
    assert.equal(ended(5500), [2, 3, 1]);
    match ([b(5504), b(5505), b(5506)]) {
        own [_, ..rest] => {
            assert.equal(ended(5500), [2, 3, 1, 4]);
            assert.equal(rest.length(), 2);
        },
        _ => {},
    }
    assert.equal(ended(5500), [2, 3, 1, 4, 5, 6]);
}

test "what an object pattern skips" {
    own pair = both(5600);
    own Both { second } = pair;
    assert.equal(ended(5600), [1]);
    drop second;
    assert.equal(ended(5600), [1, 2]);
    own Both { first } = both(5602);
    assert.equal(ended(5600), [1, 2, 4]);
}

test "a guard that says no takes nothing" {
    match (b(5701)) {
        own x: B if x.id == 0 => assert.equal(1, 2),
        own y: B => {
            assert.equal(ended(5700), []);
            assert.equal(y.id, 5701);
        },
    }
    assert.equal(ended(5700), [1]);
    {
        own named = both(5702);
        match (named) {
            own Both { first, second } if first.id == 0 => assert.equal(1, 2),
            borrow whole => assert.equal(ended(5700), [1]),
        }
    }
    assert.equal(ended(5700), [1, 3, 4]);
}

function either(id: int, text: bool) -> string | B {
    if (text) {
        return "text";
    }
    b(id)
}

function text_of(id: int) -> string {
    own text: string = either(id, false) else {
        assert.equal(ended(5800), [1]);
        return "none";
    };
    text
}

test "a value that isn't what the pattern wants" {
    assert.equal(text_of(5801), "none");
    assert.equal(ended(5800), [1]);
    if (own x: B = either(5802, false)) {
        assert.equal(ended(5800), [1]);
    }
    assert.equal(ended(5800), [1, 2]);
    if (own x: string = either(5803, false)) {
        assert.equal(1, 2);
    } else {
        note(5804);
    }
    assert.equal(ended(5800).length(), 4);
}

test "what a spread replaces" {
    own old = both(5900);
    own new = Both {
        ...old,
        second: b(5903),
    };
    assert.equal(ended(5900), [2]);
    drop new;
    assert.equal(ended(5900), [2, 1, 3]);
}

test "a defer that fails" {
    {
        own q = b(6001);
        defer {
            oops(6009);
        }
        own r = b(6002);
    } catch (e) {
        Oops => {
            own p = b(6003);
        },
    };
    assert.equal(ended(6000), [2, 1, 3, 9]);
}

test "an error that another one takes the place of" {
    {
        own q = b(6101);
        defer {
            oops(6109);
        }
        own r = b(6102);
        oops(6108);
    } catch (e) {
        Oops => {
            own p = b(6103);
        },
    };
    assert.equal(ended(6100), [2, 1, 3, 8, 9]);
}

function result_lost(id: int) -> B throws Oops {
    own q = b(id + 1);
    defer {
        oops(id + 9);
    }
    return b(id + 2);
}

function tail_lost(id: int) -> B throws Oops {
    own q = b(id + 1);
    defer {
        oops(id + 9);
    }
    b(id + 2)
}

test "a result, when cleanup fails" {
    {
        own r = result_lost(6200);
        look_at(r);
    } catch (e) {
        Oops => {
            own p = b(6203);
        },
    };
    assert.equal(ended(6200), [1, 2, 3, 9]);
    {
        own r = tail_lost(6210);
        look_at(r);
    } catch (e) {
        Oops => {},
    };
    assert.equal(ended(6200), [1, 2, 3, 9, 11, 12, 19]);
}

function result_after_defer(id: int) -> B {
    defer {
        note(id + 1);
    }
    b(id + 2)
}

test "a result, when cleanup is fine" {
    own r = result_after_defer(6300);
    assert.equal(ended(6300), [1]);
    drop r;
    assert.equal(ended(6300), [1, 2]);
}

function task_fails(id: int) -> B throws Oops {
    own q = b(id + 1);
    scope {
        spawn {
            oops(id + 4)
        };
        return b(id + 2);
    }
}

test "a result, when a task fails" {
    {
        own r = task_fails(6400);
        look_at(r);
    } catch (e) {
        Oops => {
            own p = b(6403);
        },
    };
    assert.equal(ended(6400), [2, 1, 3, 4]);
}
