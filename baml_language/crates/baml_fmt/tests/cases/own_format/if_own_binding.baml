function f(value: int | string) -> int {
    if own x: int = value {
        x
    } else {
        0
    }
}
