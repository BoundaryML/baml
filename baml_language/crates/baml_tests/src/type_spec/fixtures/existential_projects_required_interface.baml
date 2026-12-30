// `Parent.Item` on a `Child` value is what `Child` says about `Parent`, never
// `Child`'s own `Item`, and never `Parent`'s default: an implementor of `Child`
// may bind `Parent.Item` to something else.
interface Parent {
    type Item = int
    function parent(self) -> Self.Item throws never
}

interface Child requires Parent {
    type Item = string
    function child(self) -> Self.Item throws never
}

interface Pinned requires Parent<Item = bool> {
    type Item = string
    function pinned(self) -> Self.Item throws never
}

function open(x: Child) -> null throws never {
    let item = x.parent();
     // ^^^^ (user.Child<Item = string> as user.Parent).Item
    null
}

function written(x: Child) -> (Child as Parent).Item throws never {
    x.parent()
}

function pinned(x: Pinned) -> bool throws never {
    let own = x.pinned();
     // ^^^ string
    x.parent()
}

function direct(x: Parent) -> int throws never {
    x.parent()
}
