// A field is read as it is. Only a method binds its receiver, even when the
// field's function type names a parameter `self`.
interface IfField {
    cb: (self: int, n: int) -> int throws never
}

function if_call(x: IfField) -> int throws never {
    let r = (x.cb)(1, 2);
     // ^ int
    r
}

function if_value(x: IfField) -> (self: int, n: int) -> int throws never {
    x.cb
}
