function f(r: int | string) -> int {
    own v: int = r /* a */ else /* b */ {
        return 0;
    };
    v
}
