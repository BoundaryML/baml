// A guard can write what its `match` is about. Every arm asks about the value
// the `match` began with.

function mgw_variable(x: int | string) -> string {
    let v = x;
    match (v) {
        let i: int => "int",
        let s: string if {
            v = 7;
            false
        } =>
            "never",
        let s: string => "str:" + s,
    }
}

// After the guard, the variable is no longer what the last arm matched.
function mgw_variable_after(x: int | string) -> int | string {
    let v = x;
    match (v) {
        let i: int => i,
        let s: string if {
            v = 7;
            false
        } =>
            "never",
        let s: string => v,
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
    let pick = (u: unknown, x: int | string) -> string {
        if (u is T) {
            return "T";
        }
        let v = x;
        match (v) {
            let i: int => "int",
            let s: string if {
                v = 7;
                false
            } =>
                "never",
            let s: string => "str:" + s,
        }
    };
    pick("q", x)
}

test "match_in_a_lambda_that_tests_a_type_variable" {
    assert.equal(mgw_in_type_scope(int.type(), "a"), "str:a");
    assert.equal(mgw_in_type_scope(string.type(), "a"), "T")
}

class MgwBox {
    v: int | string,
}

function mgw_flip(mut b: MgwBox) -> bool {
    b.v = 7;
    false
}

// The box is the same object, with another field by the last arm: no arm
// matches, and the field is not taken for a string.
function mgw_field(move b: MgwBox) -> string {
    match (b) {
        MgwBox { v: let i: int } => "int",
        MgwBox { v: let s: string } if mgw_flip(mut b) => "never",
        MgwBox { v: let s: string } => "str:" + s,
    } catch_all_panics (e) {
        baml.panics.Unreachable => "no arm",
        _ => "other",
    }
}

test "match_on_a_field_a_guard_changes" {
    assert.equal(mgw_field(MgwBox { v: 1 }), "int");
    assert.equal(mgw_field(MgwBox { v: "a" }), "no arm")
}
