// ownership: checked
//
// Borrowing parts: patterns, loops, views, and one of several places.

class Spot {
    mut x: int
    mut y: int
}

class Track {
    mut from: Spot
    mut to: Spot
}

class Writer {
    mut list: int[]
    mut at: int

    function step(mut self) -> void {
        self.list.push(self.at);
        self.at += 1;
    }

    function restart(mut self) -> void {
        self.list = [];
        self.at = 0;
    }
}

interface Named {
    mut name: string
}

class Pet {
    mut name: string

    implements Named {}
}

class Stop {
    message: string
}

test "a pattern borrows fields" {
    own point = Spot { x: 1, y: 2 };
    {
        borrow Spot { mut x, y } = point;
        x += 10;
        assert.equal(y, 2);
        assert.equal((binding_lifetime x).level, reflect.BindingLevel.BorrowMut);
        assert.equal((binding_lifetime x).depends_on, ["point.x"]);
        assert.equal((binding_lifetime y).level, reflect.BindingLevel.Borrows);
        assert.equal((binding_lifetime point.x).level, reflect.BindingLevel.Blocked);
    }
    assert.equal(point.x, 11);
}

test "a pattern in a pattern" {
    own line = Track { from: Spot { x: 0, y: 0 }, to: Spot { x: 5, y: 5 } };
    {
        borrow Track { from: Spot { mut x, y: mut other }, mut to } = line;
        x = 1;
        other = 2;
        to = Spot { x: 9, y: 9 };
    }
    assert.equal([line.from.x, line.from.y, line.to.x], [1, 2, 9]);
}

test "a pattern borrows elements from both ends" {
    own numbers = [1, 2, 3, 4];
    {
        borrow [mut first, .., mut last] = numbers else {
            assert.is_true(false);
            return;
        };
        first = 10;
        last += first;
    }
    assert.equal(numbers, [10, 2, 3, 14]);
}

test "drop ends one part" {
    own point = Spot { x: 1, y: 2 };
    borrow Spot { mut x, mut y } = point;
    x = 5;
    y = 6;
    drop x;
    assert.equal(point.x, 5);
    assert.equal((binding_lifetime point.y).level, reflect.BindingLevel.Blocked);
    drop y;
    assert.equal(point.y, 6);
}

test "a pattern of an interface" {
    own pet: Named = Pet { name: "Mia" };
    {
        borrow Named { mut name } = pet;
        name = "Leo";
    }
    assert.equal(pet.name, "Leo");
}

test "a loop changes each element" {
    own numbers = [1, 2, 3, 4, 5];
    for (borrow mut number in numbers) {
        if (number == 2) {
            continue;
        }
        if (number == 5) {
            break;
        }
        number *= 10;
    }
    assert.equal(numbers, [10, 2, 30, 40, 5]);
}

test "a loop changes parts of each element" {
    own points = [Spot { x: 1, y: 1 }, Spot { x: 2, y: 2 }];
    for (borrow Spot { mut x } in points) {
        x += 1;
    }
    for (borrow mut point in points) {
        point.y = 7;
    }
    assert.equal(points.map((p) -> { p.x }), [2, 3]);
    assert.equal(points.map((p) -> { p.y }), [7, 7]);
}

function stop_at(mut numbers: int[], limit: int) -> void throws Stop {
    for (borrow mut number in numbers) {
        number += 100;
        if (number > limit) {
            throw Stop { message: `at ${number}` };
        }
    }
}

test "an error in a loop keeps what was assigned" {
    own numbers = [1, 2, 3];
    own message = {
        stop_at(mut numbers, 101);
        "none"
    } catch (e) {
        Stop => e.message
    };
    assert.equal(message, "at 102");
    assert.equal(numbers, [101, 102, 3]);
}

function shorten_or_clear(mut value: int | string) -> void {
    match (value) {
        borrow mut text: string => {
            text = "short";
        }
        borrow mut number: int => {
            number = 0;
        }
    }
}

test "a match borrows its value" {
    own value: int | string = "a long text";
    shorten_or_clear(mut value);
    assert.equal(value, "short");
    value = 12;
    shorten_or_clear(mut value);
    assert.equal(value, 0);
}

function bump(mut n: int) -> bool {
    n += 1;
    n > 2
}

function guarded(mut points: Spot) -> string {
    match (points) {
        borrow Spot { mut x, y: 0 } if bump(mut x) => {
            x += 100;
            "first"
        }
        borrow Spot { mut x, mut y } => {
            y = x;
            "second"
        }
    }
}

test "a guard that says no puts back what it changed" {
    own point = Spot { x: 1, y: 0 };
    assert.equal(guarded(mut point), "second");
    assert.equal([point.x, point.y], [2, 2]);
    point.y = 0;
    assert.equal(guarded(mut point), "first");
    assert.equal([point.x, point.y], [103, 0]);
}

test "alternatives of a pattern borrow different places" {
    own lines = [
        Track { from: Spot { x: 1, y: 0 }, to: Spot { x: 2, y: 0 } },
        Track { from: Spot { x: 7, y: 7 }, to: Spot { x: 1, y: 0 } },
    ];
    for (borrow line in lines) {
        assert.equal(line.from.y == 0 || line.to.y == 0, true);
    }
    for (borrow mut line in lines) {
        match (line) {
            borrow Track { from: Spot { mut x, y: 0 } } | Track { to: Spot { mut x, y: 0 } } => {
                x = 50;
            }
            _ => {}
        }
    }
    assert.equal(lines.map((l) -> { l.from.x }), [50, 7]);
    assert.equal(lines.map((l) -> { l.to.x }), [2, 50]);
}

test "if and while bindings" {
    own value: int | null = 1;
    if (borrow mut number: int = value) {
        number += 1;
    }
    assert.equal(value, 2);
    while (borrow mut number: int = value) {
        number += 1;
        if (number == 5) {
            break;
        }
    }
    assert.equal(value, 5);
}

test "assigning to a borrowed field writes to the original" {
    own prices = [1, 2];
    borrow mut writer = Writer { list: mut prices, at: 0 };
    writer.list = [7];
    writer.step();
    assert.equal((binding_lifetime writer).level, reflect.BindingLevel.BorrowMut);
    assert.equal((binding_lifetime writer).depends_on, ["prices"]);
    assert.equal((binding_lifetime prices).level, reflect.BindingLevel.Blocked);
    drop writer;
    assert.equal(prices, [7, 0]);
}

test "assigning to the view leaves the original alone" {
    own prices = [1];
    {
        borrow mut writer = Writer { list: mut prices, at: 0 };
        writer.step();
        writer = Writer { list: [9], at: 5 };
        writer.step();
    }
    assert.equal(prices, [1, 0]);
}

function run(mut writer: Writer) -> int {
    writer.restart();
    writer.step();
    writer.at
}

test "a view for one call" {
    own prices = [1, 2, 3];
    assert.equal(run(mut Writer { list: mut prices, at: 5 }), 1);
    assert.equal(prices, [0]);
    Writer { list: mut prices, at: 4 }.step();
    assert.equal(prices, [0, 4]);
}

function change_one(which: int) -> int[] {
    own a = 1;
    own b = 2;
    own list = [3, 4];
    {
        borrow mut picked = if (which == 0) {
            a
        } else if (which == 1) {
            b
        } else {
            list[which - 2]
        };
        picked += 100;
    }
    [a, b, ...list]
}

test "a borrow of one of several places" {
    assert.equal(change_one(0), [101, 2, 3, 4]);
    assert.equal(change_one(1), [1, 102, 3, 4]);
    assert.equal(change_one(3), [1, 2, 3, 104]);
}

function change_or_make(q: bool, end_early: bool) -> int[] {
    own a = [1];
    borrow mut list = match (q) {
        true => a,
        false => [5]
    };
    list = [...list, 2];
    own seen = list.length();
    if (end_early) {
        drop list;
        a.push(seen);
        return a;
    }
    list.push(3);
    drop list;
    a
}

test "a borrow of a place or of something new" {
    assert.equal(change_or_make(true, true), [1, 2, 2]);
    assert.equal(change_or_make(false, true), [1, 2]);
    assert.equal(change_or_make(true, false), [1, 2, 3]);
    assert.equal(change_or_make(false, false), [1]);
}

test "a view on one of two paths" {
    own a = [1];
    own b = [2];
    for (borrow q in [true, false]) {
        borrow mut writer = if (q) {
            Writer { list: mut a, at: 10 }
        } else {
            Writer { list: mut b, at: 20 }
        };
        writer.restart();
        writer.step();
    }
    assert.equal([a, b], [[0], [0]]);
}

test "a value from a block that borrows" {
    own a = 1;
    a = {
        borrow mut inner = a;
        inner = 5;
        inner + 1
    };
    assert.equal(a, 6);
    {
        borrow mut outer = {
            borrow mut inner = a;
            inner += 1;
            inner
        };
        outer += 10;
    }
    assert.equal(a, 17);
}

function clear_one(mut a: int | string, mut b: int | string, first: bool) -> void {
    match (if (first) { a } else { b }) {
        borrow mut text: string => {
            text = "";
        }
        borrow mut number: int => {
            number = 0;
        }
    }
}

test "a match borrows one of two values" {
    own a: int | string = 1;
    own b: int | string = "b";
    clear_one(mut a, mut b, true);
    assert.equal(a, 0);
    assert.equal(b, "b");
    a = 5;
    clear_one(mut a, mut b, false);
    assert.equal(a, 5);
    assert.equal(b, "");
}
