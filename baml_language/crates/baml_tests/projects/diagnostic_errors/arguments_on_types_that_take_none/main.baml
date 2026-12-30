// Type arguments and `Name = Type` pins are errors on a type that declares no
// such parameter or associated type, wherever the type is written.

enum Color {
    Red
    Blue
}

class Plain {
    x: int
}

class Box<T> {
    value: T
}

type EnumAlias = Color<int>

class Holder<T> {
    color: Color<int>
    plain: Plain<Item = int>
    value: T<int>
}

function enum_argument(c: Color<int>) -> null { null }

function enum_arguments(c: Color<int, string>[]) -> null { null }

function enum_pin(c: Color<Item = int>) -> null { null }

function class_pin(p: Plain<Item = int>) -> null { null }

function generic_class_pin(b: Box<int, Item = int>) -> null { null }

function nested(b: Box<Plain<Item = int>>) -> null { null }

function parameter_argument<T>(t: T<int>) -> null { null }

function parameter_pin<T>(t: T<Item = int>) -> null { null }

function body<T>(t: T) -> null {
    let c: Color<int> = Color.Red
    let same: T<int> = t
    null
}

interface Source {
    type Item
}

// No error: the arguments and pins each declaration takes.
function valid<T>(c: Color, t: T, b: Box<Color>, s: Source<Item = int>) -> null { null }
