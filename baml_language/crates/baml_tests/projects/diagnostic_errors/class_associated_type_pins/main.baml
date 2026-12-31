// A class declares no associated types, so a `Name = Type` pin on one is an
// error wherever a type can appear. Each function below makes one mistake and
// gets one error.

class Plain {
    x: int
}

class Box<T> {
    value: T
}

class Holder {
    plain: Plain<Item = int>
}

type PlainAlias = Plain<Item = int>

function param(p: Plain<Item = int>) -> int {
    0
}

function returned() -> Plain<Item = int> {
    Plain { x: 1 }
}

function generic_class(b: Box<int, Item = int>) -> int {
    0
}

function generic_argument(b: Box<Plain<Item = int>>) -> int {
    0
}

function own_annotation() -> int {
    own p: Plain<Item = int> = Plain { x: 1 }
    0
}

function pattern(p: Plain | int) -> int {
    match (p) {
        own plain: Plain<Item = int> => 0,
        own n: int => n,
    }
}

function destructure(p: Plain | int) -> int {
    match (p) {
        own Plain<Item = int> { x } => x,
        own n: int => n,
    }
}

// Standard library classes are no different.
function builtin(a: baml.iter.ArrayIterator<int, Item = int>) -> int {
    0
}

interface Source {
    type Item
}

// No error: a class without pins, and a pin on an interface that declares it.
function valid(b: Box<int>, s: Source<Item = int>) -> int {
    0
}

// Two errors, one per pin, though the pattern is checked against each member
// of the union.
function two_pins_in_a_union(p: (Plain, int) | (Plain, string)) -> int {
    match (p) {
        own (Plain<A = int, B = string> { x }, _) => x,
    }
}
