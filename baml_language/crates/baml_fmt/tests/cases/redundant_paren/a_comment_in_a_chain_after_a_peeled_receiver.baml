function f(client: C, x: X, a: A) -> int {
    own v = (client).options // which options
        .with_retry(3);
    own w = (x).fld /* b */ .m0(1);
    own u = (a.b).c // c
        .d;
    v
}
