// An enum declares no type parameters and no associated types, so written type
// arguments and `Name = Type` pins are errors wherever a type can appear.
// Each function below makes one mistake and gets one error.

enum Status {
    Active
    Retired
}

class Box<T> {
    value: T
}

class Holder {
    status: Status<int>
}

type StatusAlias = Status<int>

function param(s: Status<int>) -> int {
    0
}

function returned() -> Status<int> {
    Status.Active
}

function generic_argument(s: Box<Status<int>>) -> int {
    0
}

function union_member(s: Status<int> | string) -> int {
    0
}

function let_annotation() -> int {
    let s: Status<int> = Status.Active
    0
}

function pattern(s: Status | int) -> int {
    match (s) {
        let status: Status<int> => 0,
        let n: int => n,
    }
}

function two_arguments(s: Status<int, string>) -> int {
    0
}

function pin(s: Status<Item = int>) -> int {
    0
}

// Variant types take no arguments either; the path does not resolve.
function variant_type(s: Status.Active<int>) -> int {
    0
}

// No error: the enum and its variant types without arguments.
function plain(s: Status, active: Status.Active) -> Box<Status> {
    Box<Status> { value: s }
}
