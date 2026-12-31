// A member of a union that is an associated type provides what its bound does.
interface Named {
    function name(self) -> string throws never
}

interface Has {
    type Out extends Named
    function make(self) -> Self.Out throws never
}

class Plain {
    implements Named {
        function name(self) -> string throws never { "plain" }
    }
}

function either<T extends Has>(x: T.Out | Plain) -> null throws never {
    let name = x.name();
     // ^^^^ string
    null
}
