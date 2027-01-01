// ownership: checked
//
// Loans from functions that still have something to do, in every place one can
// stand.

class Part {
    mut text: string
    id: int

    implements baml.Drop {
        function drop(last self) -> void throws never {
            note(self.id);
        }
    }
}

class Stopped {
    at: int
}

class Holds<T> {
    mut value: T
    mut ends: int

    function get(mut self) -> T lends mut { mut self } throws never {
        defer { self.ends += 1; }
        lend self.value
    }
}

function part(id: int) -> Part {
    Part { text: "part", id: id }
}

/// Ends `n`, then notes `n + 1`.
function one(n: int) -> Part lends mut { } {
    defer { note(n + 1); }
    lend part(n)
}

function stop(at: int) -> int throws Stopped {
    throw Stopped { at: at };
}

function second(a: Part, b: int) -> int {
    b
}

function last_of<T>(mut items: T[], n: int) -> T lends mut { mut items } {
    own size = items.length();
    defer { note(n + size); }
    lend items[size - 1]
}

test "a generic function" {
    own numbers = [1, 2, 3];
    {
        borrow mut x = last_of<int>(mut numbers, 30000);
        x += 10;
    }
    assert.equal(numbers, [1, 2, 13]);
    own words = ["a", "b"];
    {
        borrow mut x = last_of<string>(mut words, 30000);
        x = "c";
    }
    assert.equal(words, ["a", "c"]);
    assert.equal(ended(30000), [3, 2]);
}

test "a method of a generic class" {
    own h = Holds<Part> { value: part(30101), ends: 0 };
    {
        borrow mut x = h.get();
        x = part(30102);
        x.text = "new";
    }
    assert.equal(h.ends, 1);
    assert.equal(h.value.text, "new");
    assert.equal(ended(30100), [1]);
    own n = Holds<int> { value: 1, ends: 0 };
    {
        borrow mut x = n.get();
        x = 5;
    }
    assert.equal([n.value, n.ends], [5, 1]);
}

function with_closures(n: int) -> int[] lends mut { } {
    own found = [1];
    own total = 0;
    defer {
        found.for_each((x) -> |mut total| { total += x; });
        note(n + total);
    }
    total += 1;
    lend found
}

test "a closure inside of what waits" {
    {
        borrow mut x = with_closures(30200);
        x.push(5);
    }
    assert.equal(ended(30200), [7]);
}

test "a closure that lends, in a function with names of its own" {
    own log: int[] = [];
    own base = 30300;
    borrow mut keep = (n: int) -> Part lends { } |mut log| {
        own made = part(base + n);
        defer { log.push(n + base); }
        lend made
    };
    {
        borrow x = keep(1);
        assert.equal(x.id, 30301);
        assert.equal(ended(30300), []);
    }
    keep(2);
    assert.equal(ended(30300), [1, 2]);
    drop keep;
    assert.equal(log, [30301, 30302]);
}

test "a loan as part of something larger" {
    assert.equal(one(30401).text.length(), 4);
    assert.equal(ended(30400), [1, 2]);
    assert.equal(one(30411).id + one(30413).id, 60824);
    assert.equal(ended(30400), [1, 2, 13, 14, 11, 12]);
}

test "a later argument that throws: the loan lasts until the end of the statement" {
    second(one(30501), stop(1)) catch (e) {
        Stopped => { note(30504); 0 }
    };
    assert.equal(ended(30500), [4, 1, 2]);
}

function leaves(n: int, how: int) -> int {
    for (own i in [0, 1, 2]) {
        borrow x = one(n + 10 * i);
        if (how == 1 && i == 1) {
            break;
        }
        if (how == 2 && i == 0) {
            continue;
        }
        if (how == 3) {
            return x.id;
        }
        note(n + 10 * i + 5);
    }
    0
}

test "out of a loop and out of the function" {
    leaves(30600, 1);
    assert.equal(ended(30600), [5, 0, 1, 10, 11]);
    leaves(30700, 2);
    assert.equal(ended(30700), [0, 1, 15, 10, 11, 25, 20, 21]);
    assert.equal(leaves(30800, 3), 30800);
    assert.equal(ended(30800), [0, 1]);
}

test "a loan in the condition of a loop" {
    own turn = 0;
    while (one(30901 + 10 * turn).id < 30921) {
        note(30903 + 10 * turn);
        turn += 1;
    }
    assert.equal(ended(30900), [3, 1, 2, 13, 11, 12, 21, 22]);
}

test "a loan that is matched" {
    own text = match (one(31001)) {
        Part => "one",
    };
    assert.equal(text, "one");
    assert.equal(ended(31000), [1, 2]);
    if (one(31011).id == 31011) {
        note(31015);
    }
    assert.equal(ended(31000), [1, 2, 15, 11, 12]);
}

function with_loans(n: int) -> Part lends mut { } {
    defer {
        borrow x = one(n + 1);
        note(n + 3);
        one(n + 4);
    }
    lend part(n + 6)
}

test "loans inside of what waits" {
    {
        borrow x = with_loans(31100);
        one(31110);
    }
    assert.equal(ended(31100), [10, 11, 6, 3, 4, 5, 1, 2]);
}

function down(n: int, depth: int) -> Part lends mut { } {
    defer { note(n + depth); }
    if (depth > 0) {
        lend down(n, depth - 1)
    }
    lend part(n + 50)
}

test "a function that lends what it lends itself" {
    {
        borrow x = down(31200, 3);
        assert.equal(x.id, 31250);
        assert.equal(ended(31200), []);
    }
    assert.equal(ended(31200), [50, 0, 1, 2, 3]);
}

function in_catch(n: int) -> Part lends { } {
    defer { note(n + 1); }
    stop(n) catch (e) {
        Stopped => {
            own made = part(e.at + 2);
            defer { note(n + 3); }
            lend made
        }
    };
    lend part(n + 4)
}

test "a lend where an error was caught" {
    {
        borrow x = in_catch(31300);
        assert.equal(x.id, 31302);
        assert.equal(ended(31300), []);
    }
    assert.equal(ended(31300), [3, 2, 1]);
}

function waits(n: int) -> int lends { } {
    own size = [n];
    defer { baml.sys.sleep(baml.time.Duration.from_milliseconds(1)); }
    baml.sys.sleep(baml.time.Duration.from_milliseconds(1));
    lend size[0]
}

test "each task has loans of its own" {
    own total = 0;
    scope {
        own futures: baml.future.Future<int, never>[] = [];
        for (own i in [1, 2, 3, 4, 5, 6, 7, 8]) {
            futures.push(spawn {
                own sum = 0;
                for (own j in [1, 2, 3, 4, 5]) {
                    borrow x = waits(i * 10 + j);
                    sum += x;
                }
                sum
            });
        }
        for (own f in futures) {
            total += await f;
        }
    }
    assert.equal(total, 1920);
}

function fails_twice(n: int) -> Part lends { } throws Stopped {
    defer { stop(n + 1); }
    defer { stop(n + 2); }
    lend part(n + 3)
}

test "two errors from what waited" {
    own at = {
        borrow x = fails_twice(31400);
        note(31405);
        0
    } catch (e) {
        Stopped => e.at
    };
    assert.equal(at, 31401);
    assert.equal(ended(31400), [5, 3]);
}

test "an error from what waited, while another is on its way" {
    own at = {
        borrow x = fails_twice(31500);
        stop(31509)
    } catch (e) {
        Stopped => e.at
    };
    assert.equal(at, 31501);
    assert.equal(ended(31500), [3]);
}

test "a loan for change, one path only, in a loop" {
    own numbers = [1, 2, 3];
    for (own i in [0, 1, 2]) {
        own other = [7];
        borrow mut x = if (i == 1) {
            last_of<int>(mut numbers, 31600)
        } else {
            other[0]
        };
        x += 10;
        drop x;
        assert.equal(other[0], if (i == 1) { 7 } else { 17 });
    }
    assert.equal(numbers, [1, 2, 13]);
    assert.equal(ended(31600), [3]);
}

function optional(items: Part[], which: int) -> Part? lends { items } {
    defer { note(31701); }
    if (which >= items.length()) {
        lend null
    }
    lend items[which]
}

test "a loan that may be null" {
    own items = [part(31702)];
    {
        borrow x = optional(items, 0);
        borrow y = optional(items, 1);
        assert.equal(x?.id, 31702);
        assert.equal(y, null);
    }
    assert.equal(ended(31700), [1, 1]);
}

test "a loan that goes back into what it is from" {
    own h = Holds<int> { value: 3, ends: 0 };
    own k = Holds<int> { value: h.get() + 1, ends: 0 };
    assert.equal([h.ends, k.value], [1, 4]);
    {
        borrow mut x = h.get();
        x = k.get() + x;
    }
    assert.equal([h.value, h.ends, k.ends], [7, 2, 1]);
}

class Shared {
    mut theirs: Part[]
    mut ours: Part[]
}

function beside(mut theirs: Part[], n: int) -> Shared lends mut { mut theirs } {
    own ours = [part(n)];
    defer { note(n + ours.length()); }
    borrow mut both = Shared { theirs: mut theirs, ours: mut ours };
    lend both
}

test "a view over the caller's and the function's own" {
    own theirs = [part(31801)];
    {
        borrow mut both = beside(mut theirs, 31810);
        both.ours.push(part(31812));
        both.theirs.push(part(31802));
        both.ours = [part(31813)];
        assert.equal(ended(31800), [10, 12]);
    }
    assert.equal(theirs.length(), 2);
    assert.equal(ended(31800), [10, 12, 11, 13]);
}

test "what is copied out of a loan ends it with the statement" {
    own h = Holds<int> { value: 3, ends: 0 };
    own copied = h.get();
    assert.equal([copied, h.ends], [3, 1]);
    h.value = 4;
    assert.equal(copied, 3);
}
