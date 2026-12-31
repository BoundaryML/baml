function f(o: int[]?, a: A, b: int) -> int? {
    own v = o // c
        ?.[0];
    own w = (o) // c
        ?.[0];
    own out = a?.(b) // c
        .x.f(z).g(w);
    v
}
