// ownership: checked
//
// What a closure looks at, changes and owns, and who may call it.

class Counted {
    id: int

    implements baml.Drop {
        function drop(last self) -> void throws never {
            note(self.id);
        }
    }
}

class Cart {
    mut lines: string[]
    mut total: int

    function rename(mut self, index: int, name: string) -> void {
        self.lines[index] = name;
    }

    function each(mut self, mut with: mut (mut line: string) -> void) -> void {
        for (borrow mut line in self.lines) {
            with(mut line);
        }
    }
}

class Button {
    label: string
    mut press: mut (int) -> int throws never
}

class Gone {
    at: int
}

function counted(id: int) -> Counted {
    Counted { id: id }
}

function cart() -> Cart {
    Cart { lines: ["Chair", "Desk"], total: 0 }
}

function twice_with(mut step: mut (int) -> void) -> void {
    step(2);
    step(1);
}

function look_twice_at(step: (int) -> int) -> int {
    step(2) + step(1)
}

function call_once(own last: once (int) -> int) -> int {
    last(5)
}

function renamer(mut cart: Cart) -> (mut (string) -> void throws never) lends mut { mut cart } {
    borrow mut f = (name: string) -> |mut cart| {
        cart.rename(0, name);
    };
    lend f
}

test "a closure that changes a name" {
    own total = 0;
    [1, 2, 3].for_each((x) -> |mut total| { total += x; });
    assert.equal(total, 6);
    borrow mut add = (x: int) -> |mut total| {
        total += x;
    };
    add(1);
    add(2);
    drop add;
    assert.equal(total, 9);
    twice_with((n: int) -> |mut total| { total += n; });
    assert.equal(total, 12);
}

test "a closure that changes objects, fields and elements" {
    own c = cart();
    {
        borrow mut rename = (name: string) -> |mut c.lines| {
            c.lines[1] = name;
        };
        rename("Lamp");
        rename("Shelf");
    }
    assert.equal(c.lines, ["Chair", "Shelf"]);
    borrow mut f = (n: int) -> |mut c.total| {
        c.total += n;
    };
    twice_with(mut f);
    drop f;
    assert.equal(c.total, 3);
    own rows = [[1], [2]];
    borrow mut row = rows[1];
    twice_with((n: int) -> |mut row| { row.push(n); });
    drop row;
    assert.equal(rows, [[1], [2, 2, 1]]);
}

test "a closure that gives a name a new value" {
    own list = [1];
    twice_with((n: int) -> |mut list| { list = [n, list.length()]; });
    assert.equal(list, [1, 2]);
    own c = cart();
    twice_with((n: int) -> |mut c| {
        c = Cart { lines: [], total: c.total + n };
    });
    assert.equal(c.total, 3);
    assert.equal(c.lines, []);
}

test "a closure that looks sees what changed before it" {
    own list = [1];
    list.push(2);
    borrow size = () -> { list.length() };
    assert.equal(size(), 2);
    drop size;
    list.push(3);
    assert.equal(list.length(), 3);
}

test "numbers and strings are copied in" {
    own n = 1;
    own text = "a";
    own f = () -> { text + n.to_string() };
    n = 2;
    text = "b";
    assert.equal(f(), "a1");
}

test "a closure that is lent" {
    own c = cart();
    borrow mut rename = renamer(mut c);
    rename("Lamp");
    drop rename;
    assert.equal(c.lines[0], "Lamp");
    renamer(mut c)("Stool");
    assert.equal(c.lines[0], "Stool");
}

test "a closure that is handed a place" {
    own c = cart();
    c.each((mut line: string) -> { line = line + "!"; });
    assert.equal(c.lines, ["Chair!", "Desk!"]);
    own seen = 0;
    c.each((mut line: string) -> |mut seen| {
        seen += line.length();
        line = "";
    });
    assert.equal(seen, 11);
    assert.equal(c.lines, ["", ""]);
}

test "a closure in an object" {
    own total = 1;
    {
        borrow mut b = Button {
            label: "add",
            press: (n: int) -> |mut total| {
                total += n;
                total
            },
        };
        assert.equal((b.press)(2), 3);
        assert.equal((b.press)(3), 6);
        b.press = (n: int) -> { n };
        assert.equal((b.press)(9), 9);
    }
    assert.equal(total, 6);
}

test "a closure in a list" {
    own list = [1, 2];
    borrow steps = [(n: int) -> { n + list.length() }, (n: int) -> { list[n] }];
    assert.equal(steps[0](4), 6);
    assert.equal(steps[1](1), 2);
}

test "less than what is asked for" {
    own list = [1, 2, 3];
    assert.equal(look_twice_at((n: int) -> { list[n] }), 5);
    own looks = (n: int) -> { n * 2 };
    assert.equal(call_once(own looks), 10);
    own total = 0;
    assert.equal(call_once((n: int) -> |own list| {
        own all = list;
        all.length() + n
    }), 8);
    twice_with((n: int) -> { assert.is_true(n > 0); });
    assert.equal(total, 0);
}

test "a result that is a closure" {
    own adder = (by: int) -> {
        (n: int) -> { n + by }
    };
    own two = adder(2);
    own three = adder(3);
    assert.equal(two(1) + three(1), 7);
}

test "closures in closures change the same name" {
    own total = 0;
    twice_with((n: int) -> |mut total| {
        twice_with((m: int) -> |mut total| { total += n * m; });
    });
    assert.equal(total, 9);
}

test "a closure owns what it took until it ends" {
    own a = counted(40001);
    own show = () -> |own a| { a.id };
    assert.equal(show() + show(), 80002);
    assert.equal(ended(40000), []);
    drop show;
    assert.equal(ended(40000), [1]);
}

test "a closure that fails halfway" {
    own total = 0;
    {
        twice_with((n: int) -> |mut total| {
            total += n;
            if (n == 1) {
                throw Gone { at: n };
            }
        });
    } catch (e) {
        Gone => { total += 100; }
    };
    assert.equal(total, 103);
}

function grow(mut list: int[], own by: once () -> int) -> int[] lends mut { mut list } {
    list.push(by());
    lend list
}

test "a closure and a loan in one call" {
    own list = [1];
    own more = [7, 8];
    borrow mut x = grow(mut list, () -> |own more| {
        own all = more;
        all.length()
    });
    x.push(3);
    drop x;
    assert.equal(list, [1, 2, 3]);
}

function compose<A, B, C>(
    own f: (A) -> B throws never,
    own g: (B) -> C throws never,
) -> (A) -> C throws never {
    (x: A) -> |own f, own g| { g(f(x)) }
}

test "generic functions of functions" {
    own f = compose<int, string, int>((n: int) -> { n.to_string() }, (s: string) -> { s.length() });
    assert.equal(f(100) + f(7), 4);
}

test "a variable of a loop, in a closure of each pass" {
    own fs: (() -> int throws never)[] = [];
    for (own i in [1, 2, 3]) {
        fs.push(() -> { i * 10 });
    }
    assert.equal(fs.map((f) -> { f() }), [10, 20, 30]);
}
