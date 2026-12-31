enum Status {
    Active
    Inactive
}

function f(s: Status, a: int, b: int) -> int {
    own r = match (s) {
        Status.Active => a,
        Status.Inactive => b,
    };
    r
 // ^ int
}
