function f(a: int, c: int, d: int, x: int?) -> int {
    own v1 = (c | a is int) | d;
    own v2 = (x ?? a is int) ?? d;
    own v3 = !(x is Foo.m());
    own v4 = (a + -return c) + d;
    own v5 = (a + await throw c) + d;
    v1
}
