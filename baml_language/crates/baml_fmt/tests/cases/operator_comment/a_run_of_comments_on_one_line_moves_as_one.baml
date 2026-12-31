function f(x: int, y: int) -> int {
    own a = x - /* a */
        /* b */ /* c */ y;
    own b = x
        /* a */ /* b */
        /* c */ - y;
    own c = x /* a */
        /* b */ /* c */
        + y;
    own d = -
        /* c */ /* d */ x;
    own e = x - // a
        /* b */ /* c */ y;
    own g = x -
        /* a */ /* b */
        /* c */ y;
    a + b + c + d + e + g
}
