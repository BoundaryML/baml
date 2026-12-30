// An interface reached twice is one interface, whichever way each reference
// spells it: associated types are determined by the implementation, and a
// union's order carries no meaning.
interface IsBase {
    type Item
    function m(self) -> int throws never
    function item(self) -> Self.Item throws never
}

interface IsPinned requires IsBase<Item = int> {}
interface IsOpen requires IsBase {}

function is_pin_from_one_bound<T extends IsPinned & IsOpen>(c: T) -> int throws never {
    let n = c.m();
     // ^ int
    let i = c.item();
     // ^ int
    n + i
}

// `IsOver` requires `IsBase`, so its own `m` wins over a pinned `IsBase` too.
interface IsOver requires IsBase {
    function m(self) -> string throws never
}

function is_root_wins<T extends IsOver & IsBase<Item = int>>(c: T) -> string throws never {
    let s = c.m();
     // ^ string
    s
}

class IsC {
    implements IsBase {
        type Item = int
        function m(self) -> int throws never { 1 }
        function item(self) -> int throws never { 2 }
    }
}

function is_union<T extends IsBase<Item = int>>(c: IsC | T) -> int throws never {
    let n = c.m();
     // ^ int
    n
}

interface IsGet<A> {
    function get(self) -> A throws never
}

class IsLeft {
    implements IsGet<int | string> {
        function get(self) -> int | string throws never { 1 }
    }
}

class IsRight {
    implements IsGet<string | int> {
        function get(self) -> string | int throws never { "a" }
    }
}

function is_union_args(c: IsLeft | IsRight) -> int | string throws never {
    c.get()
}
