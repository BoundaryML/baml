function f() -> int {
    own a = (1, "a");
    own b = (1,);
    own c = ((1, 2), (3,), [4]);
    own d = (a, b)[0];
    0
}
