// A generic `implements` block covers `Box<T>` only where its bounds hold for
// EVERY `T` the scope admits: `implements<T extends Show> Show for Box<T>`
// says nothing about the `Box<T>` of an unbounded `T`. Each use of the block
// asks the scope, not only a method call.
interface Show {
    function show(self) -> string throws never
}

interface Source {
    type Item
    function next(self) -> Self.Item throws never
}

interface Sums {
    function sum(self) -> int throws never
}

class Box<T> {
    v: T
}

class Reader<S> {
    source: S
}

implements<T extends Show> Show for Box<T> {
    function show(self) -> string throws never {
        self.v.show()
    }
}

implements<T extends Show> baml.ops.Add<Box<T>> for Box<T> {
    type Output = string
    function add(self, rhs: Box<T>) -> string throws never {
        self.show() + rhs.show()
    }
}

implements<S extends Source<Item = int>> Sums for Reader<S> {
    function sum(self) -> int throws never {
        self.source.next()
    }
}

function show_it<U extends Show>(u: U) -> string throws never {
    u.show()
}

function coerced<T>(b: Box<T>) -> Show throws never {
    let shown: Show = b;
//                    ^ mismatch: expected user.Show, got user.Box<T>
//                    ^ implements: user.Box<T> does not satisfy user.Show
    shown
}

function argument<T>(b: Box<T>) -> string throws never {
    show_it(b)
//  ^^^^^^^^^^ implements: user.Box<T> does not satisfy user.Show
}

function nested<T>(b: Box<Box<T>>) -> string throws never {
    show_it(b)
//  ^^^^^^^^^^ implements: user.Box<user.Box<T>> does not satisfy user.Show
}

function operand<T>(a: Box<T>, b: Box<T>) -> string throws never {
    a + b
//  ^^^^^ !error
//  ^^^^^ operator: `+` on user.Box<T> and user.Box<T>
}

function pinned<S extends Source>(r: Reader<S>) -> Sums throws never {
    let sums: Sums = r;
//                   ^ mismatch: expected user.Sums, got user.Reader<S>
//                   ^ implements: user.Reader<S> does not satisfy user.Source<Item = int>
    sums
}

function proved<T extends Show, S extends Source<Item = int>>(b: Box<Box<T>>, r: Reader<S>) -> string throws never {
    let sums: Sums = r;
    let shown: Show = b;
    show_it(b) + (b + b)
}
