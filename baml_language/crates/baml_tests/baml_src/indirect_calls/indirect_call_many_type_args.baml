// A function value that binds more than sixteen type arguments keeps all of them.

function ic_pick18<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17>() -> string throws never {
    `${reflect.Type.of<T0>().to_string()}|${reflect.Type.of<T16>().to_string()}|${reflect.Type.of<T17>().to_string()}`
}

class IcHolder {
    function pick18<T0, T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17>(self) -> string throws never {
        `${reflect.Type.of<T16>().to_string()}|${reflect.Type.of<T17>().to_string()}`
    }
}

function ic_invoke(cb: () -> string throws never) -> string throws never { cb() }

test "function_value_with_eighteen_bound_type_args" {
    own f = ic_pick18<int, int, int, int, int, int, int, int, int, int, int, int, int, int, int, int, float, string>;
    assert.equal(ic_invoke(f), "int|float|string")
}

test "bound_method_with_eighteen_bound_type_args" {
    own h = IcHolder {};
    borrow bm = h.pick18<int, int, int, int, int, int, int, int, int, int, int, int, int, int, int, int, bool, string>;
    assert.equal(ic_invoke(bm), "bool|string")
}
