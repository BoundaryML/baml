// Narrowing reads the VALUES of a type, not only its union members: `bool`
// is `true | false` and an enum is its variants, so a test can rule either
// out. Every form of test (`is`, truthiness, `match`, `if let`, `let ... else`,
// `catch`) proves its facts the same way, and the code after a `match` or a
// `catch` keeps what every completing path agrees on, as it does after an
// `if`. Each function below only compiles with that narrowing.

class NaBox {
    v: int,
}

class NaPair {
    w: int,
}

class NaThird {
    t: int,
}

enum NaColor {
    Red,
    Green,
    Blue,
}

class NaOops {
    m: string,
}

// -- bool and enum values ----------------------------------------------------

function na_bool_is_else(b: bool) -> false {
    if (b is true) {
        return false;
    }
    b
}

function na_bool_match_rest(b: bool) -> false {
    match (b) {
        true => false,
        let rest => rest,
    }
}

function na_bool_truthy(b: bool) -> string {
    if (b) {
        let t: true = b;
        return `${t}`;
    }
    let f: false = b;
    `${f}`
}

function na_optional_bool_truthy(b: bool?) -> string {
    if (b) {
        let t: true = b;
        return `${t}`;
    }
    let rest: false | null = b;
    `${rest ?? "null"}`
}

function na_enum_is_else(c: NaColor) -> string {
    if (c is NaColor.Red) {
        return "red";
    }
    let rest: NaColor.Green | NaColor.Blue = c;
    match (rest) {
        NaColor.Green => "green",
        NaColor.Blue => "blue",
    }
}

function na_enum_match_rest(c: NaColor) -> string {
    match (c) {
        NaColor.Red => "red",
        let rest => {
            let other: NaColor.Green | NaColor.Blue = rest;
            "other"
        },
    }
}

test "bool_and_enum_values_narrow" {
    assert.equal(na_bool_is_else(true), false);
    assert.equal(na_bool_is_else(false), false);
    assert.equal(na_bool_match_rest(false), false);
    assert.equal(na_bool_truthy(true), "true");
    assert.equal(na_bool_truthy(false), "false");
    assert.equal(na_optional_bool_truthy(true), "true");
    assert.equal(na_optional_bool_truthy(null), "null");
    assert.equal(na_enum_is_else(NaColor.Red), "red");
    assert.equal(na_enum_is_else(NaColor.Blue), "blue");
    assert.equal(na_enum_match_rest(NaColor.Green), "other")
}

// -- the meet of two facts ---------------------------------------------------

function na_conjunction(x: NaBox | NaPair | NaThird) -> int {
    if (x is NaBox | NaPair && x is NaPair | NaThird) {
        return x.w;
    }
    0
}

test "conjunction_meets_both_tests" {
    assert.equal(na_conjunction(NaPair { w: 2 }), 2);
    assert.equal(na_conjunction(NaBox { v: 1 }), 0);
    assert.equal(na_conjunction(NaThird { t: 3 }), 0)
}

// -- match ---------------------------------------------------------------------

// A typed arm is only reached by what the arms before it left.
function na_typed_arm_after_null(x: NaBox | NaPair | null) -> int {
    match (x) {
        null => 0,
        let b: NaBox | null => x.v,
        _ => 1,
    }
}

// The code after a match has what every arm that completes agrees on.
function na_after_match(x: NaBox | null) -> int {
    match (x) {
        null => {
            return 0;
        },
        _ => {},
    }
    x.v
}

function na_after_match_assigns(x: NaBox | NaPair, fallback: NaBox) -> int {
    match (x) {
        let b: NaBox => {
            x = b;
        },
        let p: NaPair => {
            x = fallback;
        },
    }
    x.v
}

test "match_narrows_arms_and_after" {
    assert.equal(na_typed_arm_after_null(NaBox { v: 5 }), 5);
    assert.equal(na_typed_arm_after_null(NaPair { w: 5 }), 1);
    assert.equal(na_typed_arm_after_null(null), 0);
    assert.equal(na_after_match(NaBox { v: 7 }), 7);
    assert.equal(na_after_match(null), 0);
    assert.equal(na_after_match_assigns(NaPair { w: 1 }, NaBox { v: 9 }), 9);
    assert.equal(na_after_match_assigns(NaBox { v: 3 }, NaBox { v: 9 }), 3)
}

// -- let ... else ------------------------------------------------------------

function na_let_else(x: NaBox | null) -> int {
    let b: NaBox = x else {
        return 0;
    };
    b.v + x.v
}

function na_let_else_residual(x: NaBox | NaPair) -> int {
    let b: NaBox = x else {
        return x.w;
    };
    b.v
}

test "let_else_narrows_its_initializer" {
    assert.equal(na_let_else(NaBox { v: 4 }), 8);
    assert.equal(na_let_else(null), 0);
    assert.equal(na_let_else_residual(NaPair { w: 6 }), 6);
    assert.equal(na_let_else_residual(NaBox { v: 2 }), 2)
}

// -- catch ---------------------------------------------------------------------

function na_risky(fail: bool) -> int throws NaOops {
    if (fail) {
        throw NaOops { m: "no" };
    }
    1
}

// The base completes only where its own facts hold.
function na_after_catch(x: NaBox | null, fail: bool) -> int {
    let n = {
        if (x == null) {
            return 0;
        }
        na_risky(fail)
    } catch (e) {
        NaOops => {
            return -1;
        },
    };
    x.v + n
}

test "catch_keeps_the_facts_of_completing_paths" {
    assert.equal(na_after_catch(NaBox { v: 10 }, false), 11);
    assert.equal(na_after_catch(NaBox { v: 10 }, true), -1);
    assert.equal(na_after_catch(null, false), 0)
}
