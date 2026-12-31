// Shared isolation helpers for native ports of Rust integration fixtures.
// Each fixture is compiled as its own root package so canonical names and
// reflect.Package.current() retain the semantics of the original test.

function compile(source: string) -> reflect.Package {
    reflect.Package.compile({ "case.baml": source })
}

function call(source: string, entry: string) -> unknown {
    own package = compile(source);
    own function_ = package.get_function<() -> unknown>(entry);
    function_()
}

function string_result(value: unknown) -> string {
    own result: string = value else {
        throw "expected string result"
    };
    result
}

function int_result(value: unknown) -> int {
    own result: int = value else {
        throw "expected int result"
    };
    result
}

function bool_result(value: unknown) -> bool {
    own result: bool = value else {
        throw "expected bool result"
    };
    result
}
