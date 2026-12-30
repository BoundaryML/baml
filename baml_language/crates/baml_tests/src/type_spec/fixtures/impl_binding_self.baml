// `Self` in an implements block's associated type is the implementor, and
// `Self.Item` the member the same block gives.
interface Source {
    type Item
    type Items
    type Next
    function all(self) -> Self.Items throws never
}

class A {
    implements Source {
        type Item = int
        type Items = Self.Item[]
        type Next = Self?
        function all(self) -> int[] throws never {
            [1]
        }
    }
}

class Box<T> {
    v: T
}

implements<T> Source for Box<T> {
    type Item = T
    type Items = Self.Item[]
    type Next = Self
    function all(self) -> T[] throws never {
        [self.v]
    }
}

function all<S extends Source>(s: S) -> S.Items throws never {
    s.all()
}

function pinned<S extends Source<Items = int[]>>(s: S) -> int[] throws never {
    s.all()
}

function use(a: A, b: Box<string>) -> void throws never {
    let xs = all(a);
    xs;
//  ^^ int[]
    let ys = all(b);
    ys;
//  ^^ string[]
    pinned(a);
    let next: (Box<string> as Source).Next = b;
    let again: (A as Source).Next = a;
}
