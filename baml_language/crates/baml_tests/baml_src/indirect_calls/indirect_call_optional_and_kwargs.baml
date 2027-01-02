// Calling a function value through a type that declares optional parameters,
// with and without named arguments, for functions, closures and bound methods.

function ic_add_opt(x: int, y: int = 10) -> int throws never { x + y }
function ic_add_extra_opt(x: int, z: int = 100, y: int = 10) -> int throws never { x + y + z }
function ic_reordered_opt(x: int, b: int = 2, a: int = 3) -> int throws never { x * 100 + a * 10 + b }

class IcAcc {
    base: int,
    function add(self, x: int, y: int = 5) -> int throws never { self.base + x + y }
}

function ic_call_default(cb: (x: int, y?: int) -> int throws never) -> int throws never { cb(1) }
function ic_call_named(cb: (x: int, y?: int) -> int throws never) -> int throws never { cb(1, y = 2) }
function ic_call_swapped(cb: (x: int, y?: int) -> int throws never) -> int throws never { cb(y = 2, x = 1) }
function ic_call_two_opt(cb: (x: int, a?: int, b?: int) -> int throws never) -> int throws never { cb(1, b = 7, a = 4) }
function ic_call_narrow(cb: (x: int) -> int throws never) -> int throws never { cb(1) }

test "optional_parameter_default_through_a_function_value" {
    assert.equal(ic_call_default(ic_add_opt), 11);
    assert.equal(ic_call_narrow(ic_add_opt), 11)
}

test "named_arguments_through_a_function_value" {
    assert.equal(ic_call_named(ic_add_opt), 3);
    assert.equal(ic_call_swapped(ic_add_opt), 3)
}

test "extra_optional_parameter_keeps_its_default" {
    assert.equal(ic_call_default(ic_add_extra_opt), 111);
    assert.equal(ic_call_named(ic_add_extra_opt), 103)
}

test "named_arguments_follow_the_callee_order" {
    assert.equal(ic_call_two_opt(ic_reordered_opt), 147)
}

test "closure_through_a_narrow_function_type" {
    own offset = 50;
    own clo = (x: int) -> int throws never { offset + x };
    assert.equal(ic_call_narrow(clo), 51)
}

test "bound_method_with_an_optional_parameter" {
    own acc = IcAcc { base: 20 };
    borrow bm = acc.add;
    assert.equal(ic_call_default(bm), 26);
    assert.equal(ic_call_named(bm), 23);
    assert.equal(ic_call_swapped(bm), 23)
}
