interface Named {
    function name(self) -> string throws never
}

class Box<T extends Named> {
    value: T
}

// The error is in the callback's own type, and is reported there.
function call(callback: (box: Box<int>) -> int) -> int {
    1
}
