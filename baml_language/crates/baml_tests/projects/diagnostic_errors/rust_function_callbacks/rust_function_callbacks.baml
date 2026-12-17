// A callback without `throws` may not throw when the function is written in
// Rust: the checker cannot see what the Rust code does with the error.

class Boom {
    message: string
}

rust function plain(f: () -> int) -> int
rust function never_throws(f: () -> int throws never) -> int
rust function any_error(f: () -> int throws unknown) -> int
//rust:async
rust function passes_on(f: () -> int throws Boom) -> int throws Boom

function boom() -> int throws Boom {
    throw Boom { message: "boom" }
}

function wrong_plain() -> int {
    plain(boom)
}

function wrong_never() -> int {
    never_throws(boom)
}

function right() -> int throws Boom {
    plain(() -> { 1 }) + any_error(boom) + passes_on(boom)
}

// A BAML function without `throws` on a callback passes the error on.
function in_baml(f: () -> int) -> int {
    f()
}

function right_in_baml() -> int throws Boom {
    in_baml(boom)
}
