function f(r: int | string) -> string {
    if own v: int = r {
        "int"
    } else {
        "other"
    }
}
