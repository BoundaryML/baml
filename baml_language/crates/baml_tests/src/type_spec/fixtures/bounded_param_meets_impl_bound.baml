// A type parameter meets the bound of an implementation when its own bound pins
// at least what that bound asks for.
interface Source {
    type Item = int
    type Err = never
    function pull(self) -> Self.Item throws never
}

interface Named {
    function name(self) -> string throws never
}

class Box<T> {
    v: T
}

implement<T extends Source> Named for Box<T> {
    function name(self) -> string throws never { "box" }
}

class Ints<S extends Source<Item = int>> {
    s: S
    implements Named {
        function name(self) -> string throws never { "ints" }
    }
}

function pins_a_free_member<T extends Source<Item = string>>(x: Box<T>) -> null throws never {
    let name = x.name();
     // ^^^^ string
    null
}

function pins_one_more<T extends Source<Item = int, Err = string>>(x: Ints<T>) -> null throws never {
    let name = x.name();
     // ^^^^ string
    let named: Named = x;
     // ^^^^^ user.Named
    null
}
