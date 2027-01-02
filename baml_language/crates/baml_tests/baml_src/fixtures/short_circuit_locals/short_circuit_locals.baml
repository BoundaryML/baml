// Bindings whose value the emitter may leave on the operand stack instead of
// storing to a slot. Each function pins one shape of the predecessor-coverage
// rule in baml_compiler2_emit::analysis::is_stack_covered_phi, so the bytecode
// snapshot is the point of these — a store_var/load_var pair appearing or
// disappearing here is a classification change.

// Every edge into the use of `ok` pushes its value: the two ShortCircuit
// terminators, and the trailing assignment in the innermost rhs block. Stack
// carried, so `ok` gets no store_var/load_var.
function chained_and(a: bool, b: bool, c: bool) -> bool {
    own ok = a && b && c;
    ok
}

// The short circuit's join is merged into the `if` join, which is also the use
// block. The false edge of the `if` still reaches that block without pushing
// anything, and `let x = false` defines `x` a second time, so `x` needs a slot.
function conditional_short_circuit(a: bool, b: bool, cond: bool) -> bool {
    own x = false;
    if (cond) {
        x = a && b
    }
    x
}

// The same shape inside a loop, where stack-carrying `x` left one extra value
// on the operand stack per iteration.
function conditional_short_circuit_in_loop(items: int[], a: bool, b: bool) -> int {
    own x = false;
    own hits = 0;
    for (borrow i in items) {
        if (i > 0) {
            x = a && b
        }
        if (x) {
            hits = hits + 1
        }
    }
    hits
}

// Both arms assign `x` and fall through to its use, but `let x = 0` defines it
// once more outside them. Stack-carrying `x` pushed that initializer every
// iteration with nothing to pop it.
function initialized_local_in_branch_loop(items: int[]) -> int {
    own total = 0;
    for (borrow i in items) {
        own x = 0;
        if (i > 0) {
            x = 1
        } else {
            x = 2
        }
        total = x + total
    }
    total
}

// One predecessor of the use is a ShortCircuit joining there, the other a plain
// assignment: a mix that neither half of the old rule accepted on its own.
function mixed_join(a: bool, b: bool, cond: bool) -> bool {
    own x = if (cond) {
        a && b
    } else {
        false
    };
    x
}

// Two `??` results, each consumed only through a single-use comparison that the
// emitter re-evaluates at the final `&&`. The comparisons move to the end; the
// coalesced values must not ride the stack there, since the second would sit
// on top of the first. Each gets a slot, and the result stays right.
class ShortCircuitBox {
    items: int[]?
    tags: map<string, int>?
}

function coalesced_lengths_compared_apart() -> bool {
    own box = ShortCircuitBox { items: [], tags: { "a": 1 } };
    borrow items: int[]? = box.items;
    borrow tags: map<string, int>? = box.tags;
    own items_ok = (items?.length() ?? -1) == 0;
    own tags_ok = (tags?.length() ?? 0) == 1;
    items_ok && tags_ok
}

test "coalesced_lengths_compared_apart" {
    assert.is_true(coalesced_lengths_compared_apart())
}
