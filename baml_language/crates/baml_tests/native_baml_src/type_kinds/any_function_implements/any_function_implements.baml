// A function type implements `reflect.AnyFunction<Returns = R>` exactly when
// it returns `R`. Native only: the VM answers false for the matching
// function too.

function add(a: int, b: int) -> int throws never {
    a + b
}

function greet(s: string) -> string throws never {
    s
}

test "a function implements AnyFunction with its own return type only" {
    assert.is_true(reflect.Type.of_value(add).implements(reflect.Type.of<reflect.AnyFunction<Returns = int>>()))
    assert.is_true(!reflect.Type.of_value(greet).implements(reflect.Type.of<reflect.AnyFunction<Returns = int>>()))
}
