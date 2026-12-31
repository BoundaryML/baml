// BAML destructures with `own` patterns (`own P { a, b } = v;`,
// `own P { a: own other_a, b } = v;`). The left-hand side of `=` (or a
// compound `+=`, …) is an expression, not a pattern, and must be a place - a
// variable, a field, or an index. Any other expression is rejected at
// lowering. These previously compiled and silently did nothing: MIR
// evaluated the target into a temporary and stored the value there, leaving
// `a`, `b`, `x`, and `y` unchanged.

class P {
    a: int
    b: string
}

function mk() -> P {
    P { a: 3, b: "x" }
}

function assign_to_class_literal() -> string {
    own a = 0;
    own b = "";
    P { a: a, b: b } = mk();
    b + a.to_string()
}

function assign_to_array_literal() -> string {
    own x = 0;
    own y = 0;
    [x, y] = [1, 2];
    x.to_string() + y.to_string()
}

// A plain `=` into a class or array literal reads as a destructure, so the
// diagnostic links to the book's destructuring section; any other target,
// including a compound `+=` into a literal, gets the plain message.
function assign_to_literal_with_field_leaf(p: P) -> int {
    own y = 0;
    [p.a, y] = [1, 2];
    y
}

function compound_assign_to_array_literal() -> int {
    own x = 0;
    [x] += [1];
    x
}

function assign_to_call() -> int {
    mk() = mk();
    0
}

function assign_to_literal() -> int {
    1 = 2;
    0
}

// A path is only a place when its root is a local binding. A function or an
// enum variant has no storage (`mk = mk` previously crashed MIR lowering with
// an internal error; `Shape.Circle = Shape.Circle` silently did nothing).
enum Shape {
    Circle
    Square
}

function assign_to_function() -> int {
    mk = mk;
    0
}

function assign_to_enum_variant() -> Shape {
    Shape.Circle = Shape.Circle;
    Shape.Circle
}

// A global's contents are a place (its binding is not, which is reported
// separately as an assignment to a global).
class Settings {
    retries: int,
}

global SETTINGS = Settings { retries: 1 };

function assign_through_global() -> int {
    SETTINGS.retries = 2;
    SETTINGS.retries
}

// Places remain assignable, including through `?.` and parentheses.
function valid_targets(p: P, xs: int[], q: P?) -> int {
    own n = 0;
    n = 1;
    (n) = 2;
    p.a = 3;
    xs[0] = 4;
    q?.a = 5;
    n += xs[0];
    n
}
