function f(x: int?, a: int, b: int) -> int {
    own k = x ?? // k1
        // k2
        0;
    own l = a + /* a */
        /* b */ /* c */ b;
    own m = a - // a
        b;
    own n = a + /* a */ b;
    k
}
