// A local narrowed to a literal type by flow, then read: lowering narrows the
// read, and MIR's contract check must see why the narrow holds. Each of these
// was an internal compiler error.

// An assignment of a float constant narrows the local to that float literal.
// Float literal types keep their written digits, so `2e3` is proven by value.
function pick_float(p: bool) -> float {
    let x: float = 3.0;
    if (p) {
        x = 1.50;
    } else {
        x = 2e3;
    }
    x
}

function pick_signed_zero(p: bool) -> float {
    let x: float = 3.0;
    if (p) {
        x = 0.0;
    } else {
        x = -0.0;
    }
    x
}

test "float_assignment_narrows" {
    assert.equal(pick_float(true), 1.5);
    assert.equal(pick_float(false), 2000.0);
    assert.equal(pick_signed_zero(true), 0.0)
}

// A switch on an int's own value narrows it to an arm's literal.
function copy_matched(byte: int) -> int {
    let t: int = 0;
    match (byte) {
        237 => {
            t = byte;
        },
        _ => {},
    }
    t
}

function copy_matched_dense(byte: int) -> int {
    let t: int = 0;
    match (byte) {
        1 => {
            t = byte;
        },
        2 | 3 => {
            t = byte * 10;
        },
        4 => {
            t = byte * 100;
        },
        5 => {},
        _ => {
            t = -1;
        },
    }
    t
}

test "int_switch_arm_narrows" {
    assert.equal(copy_matched(237), 237);
    assert.equal(copy_matched(5), 0);
    assert.equal(copy_matched_dense(1), 1);
    assert.equal(copy_matched_dense(3), 30);
    assert.equal(copy_matched_dense(4), 400);
    assert.equal(copy_matched_dense(5), 0);
    assert.equal(copy_matched_dense(9), -1)
}

function narrows_assigned_bigint_to_its_literal(xs: bigint[]) -> bigint[] {
    let at = -1;
    for (let v in xs) {
        at += 1;
        v = 0n;
        xs[at] = v;
    }
    xs
}

test "an_assigned_bigint_is_its_literal" {
    assert.equal(narrows_assigned_bigint_to_its_literal([1n, 2n]), [0n, 0n])
}
