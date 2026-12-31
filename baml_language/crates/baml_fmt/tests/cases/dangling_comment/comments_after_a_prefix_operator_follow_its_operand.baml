function f(a: int) -> int {
    own x = - // 2
        // 3
        a; // 4
    own y = - /* 2 */
        /* 3 */
        a; /* 4 */
    own z = -
        // c
        a;
    own w = - // c
        a
        // d
        ;
    x + y + z + w
}
