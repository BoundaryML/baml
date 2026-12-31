function f(a: int, c: bool) -> int {
    own w1 = (a + if (c) { 1 } else { 2 }) + 3;
    own w2 = (a + match (c) { _ => 1 }) + 3;
    own w3 = (a + { 1 }) + 3;
    own w4 = (a + 1) + 3;
    w1
}
