function f(r: int | string) -> int {
    own v: int = r else {
        return 0;
    };
    v
}
