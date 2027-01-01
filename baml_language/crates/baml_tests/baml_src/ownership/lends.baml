// ownership: checked
//
// A function that lends ends for its caller only: its names and its `defer`s
// wait for the end of the loan.

class Item {
    mut name: string
    id: int

    implements baml.Drop {
        function drop(last self) -> void throws never {
            note(self.id);
        }
    }
}

class Shelf {
    mut items: Item[]
    mut count: int
    mut saved: string

    function first(mut self) -> Item lends mut { mut self.items } throws never {
        lend self.items[0]
    }

    function counter(mut self) -> int lends mut { mut self.count } throws never {
        lend self.count
    }
}

class View {
    mut items: Item[]
    mut at: int
}

class Refused {
    text: string
}

function item(id: int) -> Item {
    Item { name: "item", id: id }
}

function shelf(id: int) -> Shelf {
    Shelf { items: [item(id)], count: 1, saved: "" }
}

/// Notes `n + 3`, ends `n + 2`, notes `n + 1`.
function in_order(n: int) -> Item lends mut { } {
    defer { note(n + 1); }
    own made = item(n + 2);
    defer { note(n + 3); }
    lend made
}

test "the names and the defers wait, the last one first" {
    borrow x = in_order(20000);
    assert.equal(x.id, 20002);
    assert.equal(ended(20000), []);
    drop x;
    assert.equal(ended(20000), [3, 2, 1]);
}

test "a loan ends with its block" {
    {
        defer { note(20104); }
        borrow x = in_order(20100);
        note(20105);
    }
    assert.equal(ended(20100), [5, 3, 2, 1, 4]);
}

test "a loan nobody named ends with its statement" {
    assert.equal(in_order(20200).id, 20202);
    assert.equal(ended(20200), [3, 2, 1]);
    in_order(20210);
    assert.equal(ended(20200), [3, 2, 1, 13, 12, 11]);
}

function through(n: int) -> Item lends mut { } {
    defer { note(n + 4); }
    borrow mut x = in_order(n);
    defer { note(n + 5); }
    lend x
}

test "a loan that is lent on" {
    borrow x = through(20300);
    assert.equal(x.id, 20302);
    assert.equal(ended(20300), []);
    drop x;
    assert.equal(ended(20300), [5, 3, 2, 1, 4]);
}

function right_on(n: int) -> Item lends { } {
    defer { note(n + 4); }
    lend in_order(n)
}

test "a loan without a name that is lent on" {
    borrow x = right_on(20400);
    assert.equal(x.id, 20402);
    assert.equal(ended(20400), []);
    drop x;
    assert.equal(ended(20400), [3, 2, 1, 4]);
}

function new_one(id: int) -> Item lends mut { } {
    defer { note(id + 1); }
    lend item(id)
}

test "a value without a name lasts as long as its loan" {
    borrow x = new_one(20501);
    assert.equal(ended(20500), []);
    assert.equal(x.id, 20501);
    drop x;
    assert.equal(ended(20500), [1, 2]);
}

function edit(mut shelf: Shelf) -> Item[] lends mut { mut shelf } {
    shelf.items.push(item(20601));
    defer { shelf.saved = shelf.items[1].name; }
    lend shelf.items
}

test "a defer sees what the caller changed" {
    own s = shelf(20602);
    borrow mut items = edit(mut s);
    assert.equal(items.length(), 2);
    items[1].name = "changed";
    drop items;
    assert.equal(s.saved, "changed");
}

test "a new value for all of the loan" {
    own s = shelf(20701);
    {
        borrow mut x = s.first();
        x = item(20702);
        assert.equal(ended(20700), [1]);
    }
    assert.equal(s.items[0].id, 20702);
    {
        borrow mut n = s.counter();
        n += 5;
    }
    assert.equal(s.count, 6);
    borrow mut n = s.counter();
    n = 10;
    drop n;
    assert.equal(s.count, 10);
    s.items = [];
    assert.equal(ended(20700), [1, 2]);
}

test "a new value for something the function owns" {
    {
        borrow mut x = in_order(20800);
        x = item(20804);
        assert.equal(ended(20800), [2]);
    }
    assert.equal(ended(20800), [2, 3, 4, 1]);
    {
        borrow mut x = new_one(20810);
        x = item(20814);
        assert.equal(ended(20800), [2, 3, 4, 1, 10]);
    }
    assert.equal(ended(20800), [2, 3, 4, 1, 10, 14, 11]);
}

test "a new value for something only a borrow keeps" {
    {
        borrow mut x = item(20901);
        x = item(20902);
        assert.equal(ended(20900), [1]);
    }
    assert.equal(ended(20900), [1, 2]);
}

function number(mut n: int) -> int lends mut { mut n } {
    defer { n *= 2; }
    lend n
}

function one_more(mut n: int) -> int lends mut { mut n } {
    borrow mut x = number(mut n);
    defer { x += 1; }
    lend x
}

function assign_to(mut n: int, to: int) -> void {
    n = to;
}

test "a number that is lent for change" {
    own n = 3;
    {
        borrow mut x = number(mut n);
        x += 1;
    }
    assert.equal(n, 8);
    borrow mut y = one_more(mut n);
    y = 10;
    drop y;
    assert.equal(n, 22);
    own xs = [1, 2];
    borrow mut z = number(mut xs[1]);
    z = 5;
    drop z;
    assert.equal(xs, [1, 10]);
    own by_name = { "a": 1 };
    borrow mut w = one_more(mut by_name["a"]);
    w = 4;
    drop w;
    assert.equal(by_name, { "a": 10 });
}

test "a loan that goes into a call" {
    own n = 1;
    assign_to(number(mut n), 7);
    assert.equal(n, 14);
    own copied = number(mut n) + 1;
    assert.equal(copied, 15);
    assert.equal(n, 28);
}

function early(items: Item[], n: int) -> Item lends { items } {
    defer { note(n + 1); }
    for (borrow x in items) {
        defer { note(n + 2); }
        if (x.id == n + 5) {
            lend x
        }
        note(n + 3);
    }
    note(n + 4);
    lend items[0]
}

test "a lend in a loop" {
    own items = [item(21006), item(21005)];
    {
        borrow x = early(items, 21000);
        assert.equal(x.id, 21005);
        assert.equal(ended(21000), [3, 2]);
        note(21009);
    }
    assert.equal(ended(21000), [3, 2, 9, 2, 1]);
}

test "a loop over a loan" {
    for (borrow x in lent_items(21100)) {
        note(x.id + 1);
    }
    note(21150);
    assert.equal(ended(21100), [11, 21, 3, 10, 20, 50]);
}

function lent_items(n: int) -> Item[] lends { } {
    own items = [item(n + 10), item(n + 20)];
    defer { note(n + 3); }
    lend items
}

function made_or(which: bool, n: int, other: Item) -> Item lends { other } {
    if (which) {
        own made = item(n);
        lend made
    } else {
        lend other
    }
}

test "one or the other" {
    own other = item(21209);
    {
        borrow x = made_or(true, 21201, other);
        borrow y = made_or(false, 21202, other);
        assert.equal([x.id, y.id], [21201, 21209]);
        assert.equal(ended(21200), []);
    }
    assert.equal(ended(21200), [1]);
}

test "a loan on one path only" {
    own s = shelf(21301);
    for (own which in [true, false]) {
        borrow x = if (which) { in_order(21310) } else { s.items[0] };
        note(if (which) { 21302 } else { 21303 });
    }
    assert.equal(ended(21300), [2, 13, 12, 11, 3]);
}

function open(mut items: Item[]) -> View lends mut { mut items } {
    borrow mut view = View { items: mut items, at: 0 };
    defer { note(view.at); }
    lend view
}

test "a view, with a defer to clean up after it" {
    own items = [item(21401)];
    {
        borrow mut view = open(mut items);
        view.at = 21402;
        view.items.push(item(21403));
    }
    assert.equal(items.length(), 2);
    assert.equal(ended(21400), [2]);
}

function refuses(n: int) -> Item lends { } throws Refused {
    own made = item(n + 1);
    defer {
        note(n + 2);
        throw Refused { text: "later" };
    }
    lend made
}

test "an error from what waited comes from where the loan ends" {
    {
        borrow x = refuses(21500);
        note(21503);
    } catch (e) {
        Refused => { note(21504); }
    };
    assert.equal(ended(21500), [3, 2, 1, 4]);
    {
        borrow x = refuses(21510);
        drop x;
        note(21520);
    } catch (e) {
        Refused => { note(21514); }
    };
    assert.equal(ended(21500), [3, 2, 1, 4, 12, 11, 14]);
}

function put_later(mut n: int) -> int lends mut { mut n } throws Refused {
    defer {
        n = 50;
        throw Refused { text: "later" };
    }
    lend n
}

test "what was lent goes back when the end of the loan fails" {
    own n = 1;
    {
        borrow mut x = put_later(mut n);
        x = 2;
    } catch (e) {
        Refused => {}
    };
    assert.equal(n, 50);
}

test "an error in the block of a loan" {
    {
        borrow x = in_order(21600);
        throw Refused { text: "now" };
    } catch (e) {
        Refused => { note(21604); }
    };
    assert.equal(ended(21600), [3, 2, 1, 4]);
}

function never_lends(n: int) -> Item lends { } throws Refused {
    own made = item(n + 1);
    defer { note(n + 2); }
    if (n > 0) {
        throw Refused { text: "no" };
    }
    lend made
}

test "a function that throws before it lends" {
    {
        borrow x = never_lends(21700);
        note(21703);
    } catch (e) {
        Refused => {}
    };
    assert.equal(ended(21700), [2, 1]);
}

test "a closure that lends" {
    own keep = (n: int) -> Item lends { } {
        own made = item(n + 1);
        defer { note(n + 2); }
        lend made
    };
    {
        borrow x = keep(21800);
        assert.equal(x.id, 21801);
        assert.equal(ended(21800), []);
    }
    assert.equal(ended(21800), [2, 1]);
}

interface Lender {
    function get(mut self, n: int) -> Item lends mut { mut self } throws never;
}

class Box {
    mut item: Item
    mut looks: int

    implements Lender {
        function get(mut self, n: int) -> Item lends mut { mut self } throws never {
            defer {
                self.looks += 1;
                note(n);
            }
            lend self.item
        }
    }
}

function look_twice(mut from: Lender, n: int) -> void {
    {
        borrow x = from.get(n);
        note(n + 1);
    }
    from.get(n + 2);
}

test "a method of an interface that lends" {
    own any: Lender = Box { item: item(21910), looks: 0 };
    look_twice(mut any, 21901);
    assert.equal(ended(21900), [2, 1, 3]);
    own b = Box { item: item(21909), looks: 0 };
    {
        borrow mut x = b.get(21905);
        x = item(21908);
    }
    assert.equal(b.item.id, 21908);
    assert.equal(b.looks, 1);
    assert.equal(ended(21900), [2, 1, 3, 9, 5]);
}

function counts(n: int) -> int[] lends { } {
    own found = [0];
    defer { note(n + found.length()); }
    scope {
        spawn { note(n + 1); };
        lend found
    }
}

test "the tasks of a scope are done before the loan begins" {
    {
        borrow x = counts(22000);
        assert.equal(ended(22000), [1]);
        assert.equal(x, [0]);
        note(22005);
    }
    assert.equal(ended(22000), [1, 5, 1]);
}

function first_of(own spare: Item, items: Item[]) -> Item lends { items } {
    lend items[spare.id - spare.id]
}

test "what the function owned ends with the loan too" {
    own items = [item(22101)];
    borrow x = first_of(item(22102), items);
    assert.equal(ended(22100), []);
    drop x;
    assert.equal(ended(22100), [2]);
}

function found_by(item: Item, items: Item[]) -> Item lends { items } {
    lend items[item.id - item.id]
}

function with_spare(items: Item[], n: int) -> Item lends { items } {
    lend found_by(item(n + 2), items)
}

test "what the last line made and doesn't lend ends at the lend" {
    own items = [item(22201)];
    borrow x = with_spare(items, 22200);
    assert.equal(ended(22200), [2]);
    assert.equal(x.id, 22201);
}

function gives_away(n: int) -> Item lends { } {
    own made = item(n + 1);
    own other = item(n + 2);
    defer { consume(own made); }
    lend other
}

test "a defer that gives away what waited" {
    {
        borrow x = gives_away(22300);
        assert.equal(ended(22300), []);
    }
    assert.equal(ended(22300), [1, 2]);
}

test "two loans, the last one first" {
    {
        borrow x = in_order(22400);
        borrow y = in_order(22410);
    }
    assert.equal(ended(22400), [13, 12, 11, 3, 2, 1]);
}
