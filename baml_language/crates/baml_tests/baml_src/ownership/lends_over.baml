// ownership: checked
//
// When a loan is over, and what the caller may use before that.

class Gauge {
    mut at: int
}

class Carries {
    it: Part
}

/// Notes `n + 1` at the end of the loan.
function gauge(mut g: Gauge, n: int) -> int lends mut { mut g } {
    defer { note(n + 1); }
    lend g.at
}

/// Notes `n + 2`.
function lift(mut g: Gauge, n: int) -> int {
    note(n + 2);
    g.at += 100;
    1
}

function add(mut n: int) -> int {
    n += 10;
    0
}

/// `n`, as a value the compiler doesn't know.
function given(n: int) -> int {
    n
}

// A copy is enough

test "a loan that is only copied is over right away" {
    own g = Gauge { at: 1 };
    own sum = gauge(mut g, 32000) + lift(mut g, 32000);
    assert.equal(ended(32000), [1, 2]);
    assert.equal([sum, g.at], [2, 101]);
}

test "a copied loan in an assignment to what it was lent from" {
    own g = Gauge { at: 1 };
    g.at = gauge(mut g, 32100) + 1;
    assert.equal(g.at, 2);
    g.at += gauge(mut g, 32110);
    assert.equal(g.at, 4);
    own n = 1;
    n = number(mut n) + add(mut n);
    assert.equal(n, 1);
    own both = [number(mut n), add(mut n), number(mut n)];
    assert.equal(both, [1, 0, 12]);
}

test "a copied loan in a condition" {
    own g = Gauge { at: 1 };
    if (gauge(mut g, 32200) == 1) {
        g.at = 7;
    }
    assert.equal(g.at, 7);
    match (gauge(mut g, 32210)) {
        7 => { g.at = 1; },
        _ => {}
    }
    assert.equal(g.at, 1);
    own passes = 0;
    while (gauge(mut g, 32220) < 3) {
        g.at += 1;
        passes += 1;
    }
    assert.equal([g.at, passes], [3, 2]);
}

test "a borrow of a number is not a copy" {
    own g = Gauge { at: 1 };
    {
        borrow mut at = gauge(mut g, 32300);
        at = 5;
        assert.equal(ended(32300), []);
    }
    assert.equal(ended(32300), [1]);
    match (gauge(mut g, 32300)) {
        borrow mut at => { at += 1; }
    }
    assert.equal(g.at, 6);
}

// What isn't in the clause

function sets(mut n: int) -> Part lends mut { } {
    n = 5;
    lend part(33001)
}

test "a number outside the clause" {
    own n = 1;
    borrow x = sets(mut n);
    assert.equal(n, 5);
    n = 10;
    drop x;
    assert.equal(n, 10);
}

function renames(mut p: Part, n: int) -> Part lends mut { } {
    p.text = "seen";
    lend part(n)
}

test "an object outside the clause" {
    {
        own p = part(33101);
        {
            borrow x = renames(mut p, 33103);
            assert.equal(p.text, "seen");
            p = part(33102);
            assert.equal(ended(33100), [1]);
        }
        assert.equal(p.id, 33102);
    }
    assert.equal(ended(33100), [1, 3, 2]);
}

test "an element outside the clause" {
    own xs = [1, 2];
    borrow x = sets(mut xs[1]);
    xs.remove_at(0);
    drop x;
    assert.equal(xs, [5]);
}

function looked_at(mut n: int) -> int lends { n } {
    n += 1;
    lend n
}

test "a place that is listed without `mut` is open to look at" {
    own n = 1;
    borrow x = looked_at(mut n);
    assert.equal([x, n], [2, 2]);
}

function through_a_name(mut g: Gauge, to: int) -> Part lends mut { } {
    borrow mut at = g.at;
    at = to;
    lend part(33201)
}

function through_a_match(mut g: Gauge, other: bool, to: int) -> Part lends mut { } {
    own spare = Gauge { at: 0 };
    match (if (other) { spare.at } else { g.at }) {
        borrow mut at => {
            at = to;
            lend part(33202)
        }
    }
}

test "a name in the function borrows something outside the clause" {
    own g = Gauge { at: 1 };
    borrow x = through_a_name(mut g, 5);
    assert.equal(g.at, 5);
    g.at = given(9);
    drop x;
    assert.equal(g.at, 9);
    borrow y = through_a_match(mut g, false, 6);
    assert.equal(g.at, 6);
    g.at = given(7);
    drop y;
    assert.equal(g.at, 7);
}

/// Notes the count after the loan.
function counts_on(mut g: Gauge, n: int) -> Part lends mut { mut g } {
    borrow mut at = g.at;
    defer { at += 1; }
    lend part(n)
}

/// Puts another part in its own list after the loan.
function own_place(n: int) -> Part lends mut { } {
    own parts = [part(n + 1)];
    borrow mut first = parts[0];
    defer { first = part(n + 2); }
    lend part(n + 3)
}

test "a name that a `defer` still changes" {
    own g = Gauge { at: 1 };
    { borrow x = counts_on(mut g, 33301); }
    assert.equal(g.at, 2);
    { borrow x = own_place(33310); }
    assert.equal(ended(33310), [3, 1, 2]);
}

function one_of(mut a: int, mut b: int, first: bool) -> int lends mut { mut a, mut b } {
    lend if (first) { a } else { b }
}

test "`lend` takes an `if`" {
    own a = 1;
    own b = 2;
    { borrow mut x = one_of(mut a, mut b, false); x = 9; }
    assert.equal([a, b], [1, 9]);
}

// The last expression of a block

function seen(p: Part) -> Part lends { p } {
    defer { note(p.id + 20); }
    lend p
}

test "a loan in the last expression ends before the block's names" {
    own n = { own p = part(34001); second(seen(p), 1) };
    assert.equal(ended(34000), [21, 1]);
    own m = if (n == 1) { own p = part(34002); second(seen(p), 2) } else { 0 };
    assert.equal(ended(34000), [21, 1, 22, 2]);
    assert.equal([n, m], [1, 2]);
}

test "a value in the last expression ends with the block" {
    own n = { defer { note(34103); } second(part(34101), 1) };
    note(34102);
    assert.equal(ended(34100), [1, 3, 2]);
}

test "the value of a block lasts with who borrows it" {
    {
        borrow x = { defer { note(34202); } part(34201) };
        assert.equal(ended(34200), [2]);
    }
    assert.equal(ended(34200), [2, 1]);
    {
        borrow x = { defer { note(34212); } one(34213) };
        assert.equal(x.id, 34213);
        assert.equal(ended(34200), [2, 1, 12]);
    }
    assert.equal(ended(34200), [2, 1, 12, 13, 14]);
}

// Errors at the end

function ends_badly(n: int) -> Part lends { } throws Stopped {
    defer { stop(n + 1); }
    lend part(n)
}

test "a `catch` around the block gets the error" {
    own at = { second(ends_badly(35001), 1) } catch (e) { Stopped => e.at };
    assert.equal(at, 35002);
    assert.equal(ended(35000), [1]);
}

function carries(n: int) -> Part lends { } throws Carries {
    defer { throw Carries { it: part(n + 1) }; }
    lend part(n + 3)
}

test "what an error of `drop` owns ends with it" {
    borrow x = carries(35100);
    { drop x; } catch (e) { Carries => { note(35108); } };
    assert.equal(ended(35100), [3, 8, 1]);
    borrow y = carries(35110);
    { drop y; } catch (e) { _ => { note(35118); } };
    assert.equal(ended(35100), [3, 8, 1, 13, 18, 11]);
}

function too_early(n: int) -> int throws Stopped {
    borrow x = ends_badly(n) catch (e) { Stopped => { return 1; } };
    note(x.id + 5);
    2
}

test "a `catch` around the call alone is too early" {
    own at = too_early(35200) catch (e) { Stopped => e.at };
    assert.equal(at, 35201);
    assert.equal(ended(35200), [5, 0]);
}

/// Nothing is left of the loan after the `catch`.
function copied(mut g: Gauge) -> int throws never {
    number_or_error(mut g) catch (e) { Stopped => e.at }
}

function number_or_error(mut g: Gauge) -> int lends { g } throws Stopped {
    defer { stop(35301); }
    lend g.at
}

test "a `catch` around a copied loan is in time" {
    own g = Gauge { at: 1 };
    assert.equal(copied(mut g), 35301);
}

// The cleanup has values of its own

function lists_it(n: int) -> Part lends { } {
    own p = part(n);
    defer { own all = [p]; note(n + all.length()); }
    lend part(n + 2)
}

function lists_any<T>(own value: T, n: int) -> Part lends { } {
    defer { own all: T[] = [value]; note(n + all.length()); }
    lend part(n + 2)
}

test "a `defer` that waits makes a list" {
    lists_it(36000);
    assert.equal(ended(36000), [2, 1, 0]);
    lists_any(part(36010), 36010);
    assert.equal(ended(36000), [2, 1, 0, 12, 11, 10]);
}
