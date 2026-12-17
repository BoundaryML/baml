// A generic method specialized at the binding site (`b.describe<string>`)
// keeps the receiver's class type argument and its own method type argument
// alongside a `let type` bound from a runtime argument.

class Box<T> {
    value: T,
    function describe<U>(self, extra: reflect.Type) -> string throws never {
        let type Local = extra;
        `${reflect.Type.of<T>().to_string()}|${reflect.Type.of<U>().to_string()}|${reflect.Type.of<Local>().to_string()}`
    }
}

class Plain {
    function tag<U>(self, extra: reflect.Type) -> string throws never {
        let type Local = extra;
        `${reflect.Type.of<U>().to_string()}|${reflect.Type.of<Local>().to_string()}`
    }
}

test "a specialized bound method of a generic receiver" {
    let b = Box<int> { value: 1 };
    let spec = b.describe<string>;
    assert.equal(spec(reflect.Type.of<bool>()), "int|string|bool")
}

test "a specialized bound method of a plain receiver" {
    let p = Plain {};
    let p_spec = p.tag<float>;
    assert.equal(p_spec(reflect.Type.of<int[]>()), "float|int[]")
}
