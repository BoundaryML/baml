class Ok {
    value: string,
}

class Warn {
    value: string,
}

function f(r: Ok | Warn) -> string {
    if own s: Ok | Warn = r {
        s.value
    } else {
        "none"
    }
}
