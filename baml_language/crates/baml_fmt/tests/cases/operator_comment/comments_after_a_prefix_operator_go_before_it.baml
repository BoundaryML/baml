function f(x: int) -> int {
    own a = -/* c */ x;
    own b = - // c
        x;
    own c = -
        // c
        x;
    own d = !/* n */!x;
    a + b + c + d
}
