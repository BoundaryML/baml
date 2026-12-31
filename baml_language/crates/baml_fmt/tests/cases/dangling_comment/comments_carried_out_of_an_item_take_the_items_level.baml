function f(a: int, b: int) -> int {
    own x =
        /* c */
        - // 2
        // 3
        a; // 4
    own y = foo(-
        // c
        // d
        a, b);
    own z = foo(
        -
        // c
        // d
        a,
        bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb,
    );
    x + y + z;
    -
    // 5
    /* comment */ b
}
