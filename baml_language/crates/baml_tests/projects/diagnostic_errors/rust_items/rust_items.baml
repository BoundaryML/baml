// Rust items (`rust class`, `rust function`, `builtin function`) belong to the
// standard library. Outside it each is refused; the rules a rust item brings
// are reported alongside, since it is still lowered: a rust class declares no
// fields and no literal builds one, a bodiless function takes no body, no
// open `throws _` and no place in an interface or implementation block, and
// a `//rust:` directive sits only on a rust function.

rust class Bare {}

rust class WithFields {
    n: int,
}

function build() -> Bare {
    Bare {}
}

rust function native_value() -> int

builtin function intrinsic_value() -> int

rust function with_body() -> int {
    1
}

rust function open_throws() -> int throws _

//rust:allow_object_writes
function directive_on_plain_function() -> int {
    1
}

interface Shape {
    rust function area(self) -> float
}

class Square {
    side: float,

    implements Shape {
        rust function area(self) -> float
    }
}

// The attribute that `rust class` replaced is no longer recognized.
class OldSpelling {
    @@rust_type
}
