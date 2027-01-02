// A guard can write what its `match` is about. Every arm asks about the value
// the `match` began with.

function mgw_variable(x: int | string) -> string {
    own v = x;
    match (v) {
        borrow i: int => "int",
        borrow s: string if {
            v = 7;
            false
        } =>
            "never",
        borrow s: string => "str:" + s,
    }
}

// After the guard, the variable is no longer what the last arm matched.
function mgw_variable_after(x: int | string) -> int | string {
    own v = x;
    match (v) {
        borrow i: int => i,
        borrow s: string if {
            v = 7;
            false
        } =>
            "never",
        borrow s: string => v,
    }
}

test "match_keeps_the_value_a_guard_writes_over" {
    assert.equal(mgw_variable("a"), "str:a");
    assert.equal(mgw_variable(1), "int");
    assert.equal(mgw_variable_after("a"), 7)
}

// The same inside a `let type`, whose variable the lambda tests for.
function mgw_in_type_scope(t: reflect.Type, x: int | string) -> string {
    let type T = t;
    own pick = (u: unknown, x: int | string) -> string {
        if (u is T) {
            return "T";
        }
        own v = x;
        match (v) {
            borrow i: int => "int",
            borrow s: string if {
                v = 7;
                false
            } =>
                "never",
            borrow s: string => "str:" + s,
        }
    };
    pick("q", x)
}

test "match_in_a_lambda_that_tests_a_type_variable" {
    assert.equal(mgw_in_type_scope(int.type(), "a"), "str:a");
    assert.equal(mgw_in_type_scope(string.type(), "a"), "T")
}

class MgwBox {
    mut v: int | string,
}

function mgw_flip(mut b: MgwBox) -> bool {
    b.v = 7;
    false
}

// The box is the same object, with another field by the last arm: no arm
// matches, and the field is not taken for a string.
function mgw_field(mut b: MgwBox) -> string {
    match (b) {
        MgwBox { v: borrow i: int } => "int",
        MgwBox { v: string } if mgw_flip(mut b) => "never",
        MgwBox { v: borrow s: string } => "str:" + s,
    } catch_all_panics (e) {
        baml.panics.Unreachable => "no arm",
        _ => "other",
    }
}

test "match_on_a_field_a_guard_changes" {
    own b1 = MgwBox { v: 1 };
    own b2 = MgwBox { v: "a" };
    assert.equal(mgw_field(mut b1), "int");
    assert.equal(mgw_field(mut b2), "no arm")
}
