function f(r: int | string | bool) -> string {
    if own v: int = r {
        "int"
    } else if own v: string = r {
        v
    } else {
        "bool"
    }
}
