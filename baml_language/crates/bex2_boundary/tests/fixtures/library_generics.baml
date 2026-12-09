// Generic functions called from a host (`baml_lib_instantiate`, tests in
// tests/library_e2e.rs).

class Person {
    name: string,
    age: int,
}

class Box<T> {
    value: T,
}

class Pair<A, B> {
    first: A,
    second: B,
}

class Stack<T> {
    items: T[],

    function peek(self) -> T? {
        if (self.items.length() == 0) { null } else { self.items[self.items.length() - 1] }
    }

    function size(self) -> int throws never { self.items.length() }
}

function plain(x: int) -> int throws never { x }

function first<T>(items: T[]) -> T { items[0] }

function identity<T>(x: T) -> T throws never { x }

function nothing_of<T>() -> T? throws never { null }

function repeat<T>(x: T, n: int) -> T[] throws never {
    let out: T[] = [];
    let i = 0;
    while (i < n) {
        out.push(x);
        i += 1;
    }
    out
}

function wrap<T>(x: T) -> Box<T> throws never { Box<T> { value: x } }

function unwrap<T>(b: Box<T>) -> T throws never { b.value }

function pair<A, B>(a: A, b: B) -> Pair<A, B> throws never { Pair<A, B> { first: a, second: b } }

function swap<A, B>(p: Pair<A, B>) -> Pair<B, A> throws never {
    Pair<B, A> { first: p.second, second: p.first }
}

function apply_t<T, U>(f: (T) -> U throws never, x: T) -> U { f(x) }

function throw_t<T>(x: T) -> int throws T { throw x }

function slow_identity<T>(x: T, ms: int) -> T {
    baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
    x
}

function const_fn<T>(x: T) -> () -> T throws never {
    () -> T { x }
}

// A bound that pins an associated type (`instantiate_checks_bounds`).
interface Source {
    type Item
    function next_item(self) -> Self.Item throws never
}

class NameSource {
    name: string

    implements Source {
        type Item = string
        function next_item(self) -> string throws never { self.name }
    }
}

class CountSource {
    n: int

    implements Source {
        type Item = int
        function next_item(self) -> int throws never { self.n }
    }
}

function take_pinned<S extends Source<Item = string>>(s: S) -> S.Item throws never {
    s.next_item()
}

// `T.Item` for generic implementors (`projections_of_generic_implementors`):
// one and two parameters, bindings that nest the parameter, and a narrower
// pattern (`Fixed<int>` only).
interface Bag {
    type Item
    function item(self) -> Self.Item throws never
}

class Wrap<U> {
    v: U

    implements Bag {
        type Item = U[]
        function item(self) -> U[] throws never { [self.v, self.v] }
    }
}

class Two<A, B> {
    a: A
    b: B

    implements Bag {
        type Item = map<string, B>
        function item(self) -> map<string, B> throws never {
            let m: map<string, B> = { "b": self.b };
            m
        }
    }
}

class Nest<U> {
    v: U

    implements Bag {
        type Item = Wrap<U>
        function item(self) -> Wrap<U> throws never { Wrap { v: self.v } }
    }
}

class Fixed<U> {
    v: U
}

implements Bag for Fixed<int> {
    type Item = string
    function item(self) -> string throws never { "fixed " + self.v.to_string() }
}

function bag_item<T extends Bag>(b: T) -> T.Item throws never {
    b.item()
}

function bag_items<T extends Bag>(bs: T[]) -> T.Item[] throws never {
    let out: T.Item[] = [];
    for (let b in bs) {
        out.push(b.item());
    }
    out
}
