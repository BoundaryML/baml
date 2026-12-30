// `T.Item` is the `Item` of the interface `T` is bounded by, although that
// interface requires another with an `Item` of its own and pins the two equal.
// The two spellings below are one type.
interface Parent {
    type Item
    function get(self) -> Self.Item throws never
}

interface Child requires Parent<Item = Self.Item> {
    type Item
    function own(self) -> Self.Item throws never
}

function plain<T extends Child>(t: T) -> T.Item throws never {
    let v = t.get();
     // ^ (T as user.Child).Item
    v
}

function qualified<T extends Child>(t: T) -> (T as Parent).Item throws never {
    let v = t.own();
     // ^ (T as user.Child).Item
    v
}

// What a bound pins says nothing about which member a projection names.
interface Pair {
    type A
    type B
    function b(self) -> Self.B throws never
}

function other_member<T extends Pair<A = int>>(t: T) -> T.B throws never {
    let v: T.B = t.b();
     // ^ (T as user.Pair).B
    v
}
