// Panic declarations the checker accepts. These are never called: this
// folder compiling cleanly, with no E0097 warning, is the check.

// `//baml:in_class_only` interfaces and `baml.panics.Panic` are implemented in
// a class body.
//baml:in_class_only
interface Redacted {}

class Secret {
    value: string,
    implements Redacted {}
}

class InvariantViolation {
    message: string,
    implements baml.panics.Panic {}
}

// An interface requiring `baml.panics.Panic` may be implemented out of body
// once the class implements `Panic` in its body, and a bound on it is a panic.
interface DomainPanic requires baml.panics.Panic {
    function code(self) -> int throws never;
}

class BadInput {
    detail: string,
    implements baml.panics.Panic {}
}

implement DomainPanic for BadInput {
    function code(self) -> int throws never { 400 }
}

function raise_domain<T extends DomainPanic>(move p: T) -> never throws never {
    throw p;
}

// Panics never enter `throws`: a user panic, a generic panic class, and a
// `T extends baml.panics.Panic` are all `throws never`, and a mix of a panic
// and an error throws only the error.
class MyPanic {
    message: string,
    implements baml.panics.Panic {}
}

class BoxPanic<T> {
    value: T,
    implements baml.panics.Panic {}
}

class MyError {
    message: string,
}

function raise_panic() -> int throws never {
    throw MyPanic { message: "boom" };
}

function raise_box_panic() -> int throws never {
    throw BoxPanic<int> { value: 42 };
}

function raise_mixed(cond: bool) -> int throws MyError {
    if (cond) {
        throw MyPanic { message: "boom" };
    } else {
        throw MyError { message: "err" };
    }
}

function raise_generic<T extends baml.panics.Panic>(move p: T) -> never throws never {
    throw p;
}

// `catch_all_panics` is exhaustive with a `baml.panics.Panic` or `_` arm, as is
// `catch_all` with `_`, and a caught panic may be rethrown.
function throw_my_error() -> int throws MyError {
    throw MyError { message: "err" };
}

function via_interface() -> int throws never {
    throw_my_error() catch_all_panics (e) {
        MyError => 1,
        let p: baml.panics.Panic => {
            let _ = p;
            2
        }
    }
}

function via_wildcard() -> int throws never {
    throw_my_error() catch_all_panics (e) {
        _ => 0
    }
}

function via_catch_all() -> int throws never {
    throw_my_error() catch_all (e) {
        _ => 0
    }
}

function rethrow_panic_from_catch_all_panics() -> int throws never {
    (1 / 0) catch_all_panics (e) {
        _ => throw e
    }
}
