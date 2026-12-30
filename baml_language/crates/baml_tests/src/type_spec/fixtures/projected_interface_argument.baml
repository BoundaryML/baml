// `implement<T extends Has> Conv<T.Out> for Box<T>` gives each `Box<X>` the
// `Conv` of what `X.Out` is.
interface Has {
    type Out
    function make(self) -> Self.Out throws never
}

interface Conv<X> {
    function conv(self) -> X throws never
}

implement Has for int {
    type Out = string
    function make(self) -> string throws never { "made" }
}

class Box<T> {
    v: T
}

implement<T extends Has> Conv<T.Out> for Box<T> {
    function conv(self) -> T.Out throws never { self.v.make() }
}

class Plain {
    implements Conv<string> {
        function conv(self) -> string throws never { "plain" }
    }
}

function through_bound<C extends Conv<string>>(c: C) -> string throws never {
    c.conv()
}

function calls(x: Box<int>, either: Plain | Box<int>) -> null throws never {
    let bound = through_bound(x);
     // ^^^^^ string
    let conv: Conv<string> = x;
     // ^^^^ user.Conv<string>
    let member = either.conv();
     // ^^^^^^ string
    null
}
