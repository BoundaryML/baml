function f(r: int | string) -> void {
    if own v: int = r {
        own _ = v;
    }
}
