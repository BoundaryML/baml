function f(a: int, b: int, c: int, d: int) -> int {
    own v1 = (c * -a) * d;
    own v2 = (c * await a) * d;
    own v3 = (c + -a) + d;
    own v4 = -(a * b);
    own v5 = (-a) * b;
    v1
}
