// Panic contracts: an interface requiring `baml.panics.Panic` needs the in-body
// impl; a panic in a `throws` clause is extraneous (E0097 warning) on bodies
// and on bodyless interface methods; `catch_all_panics` is never exhaustive
// without a `baml.panics.Panic` (or `_`) arm; `baml.errors.Panic` does not
// exist.

class MyPanic {
    message: string,
    implements baml.panics.Panic {}
}

class MyError {
    message: string,
}

// Implementing `DomainPanic` requires implementing `baml.panics.Panic`.
interface DomainPanic requires baml.panics.Panic {
    function code(self) -> int throws never;
}

class NotAPanic {
    detail: string,
}

implement DomainPanic for NotAPanic {
    function code(self) -> int throws never { 400 }
}

// A panic in a body-bearing function's `throws` clause.
function bad() -> int throws MyPanic {
    throw MyPanic { message: "boom" };
}

// A panic in a bodyless interface method's `throws` clause, alone or in a
// union.
interface Runner {
    function run(self) -> int throws MyPanic;
}

interface MixedRunner {
    function run(self) -> int throws MyError | baml.panics.Panic;
}

// Concrete panic classes never cover the open `baml.panics.Panic`: E0062
// names it.
function throw_my_error() -> int throws MyError {
    throw MyError { message: "err" };
}

function caller() -> int {
    throw_my_error() catch_all_panics (e) {
        MyError => 1,
        MyPanic => 2,
        baml.panics.DivisionByZero => 3,
    }
}

// `Panic` lives in `baml.panics`, not `baml.errors`.
function moved(p: baml.errors.Panic) -> int {
    0
}
