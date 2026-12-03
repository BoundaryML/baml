// A `rust class` keeps its state in Rust. Outside the standard library the
// declaration itself is refused; the rules it brings are reported alongside,
// since the class is still lowered: such a class declares no fields, and no
// literal builds one. `@@rust_type`, which it replaces, is no attribute.

rust class Bare {}

rust class WithFields {
    n: int,
}

class OldAttribute {
    @@rust_type
}

function build() -> Bare {
    Bare {}
}
