function f(t: (int, string)) -> int {
    own (a, b) = t;
    own (c,) = (1,);
    match (t) {
        (0, _) => 0,
        own (x, "a" | "b") => x,
        own ((1, 2), y) => 1,
        own (z,) => z,
        _ => 2,
    }
}
