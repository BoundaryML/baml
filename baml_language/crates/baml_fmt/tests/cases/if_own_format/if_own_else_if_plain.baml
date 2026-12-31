function f(r: int | string) -> string {
    if own v: int = r {
        "int"
    } else if r is string {
        "str"
    } else {
        "other"
    }
}
