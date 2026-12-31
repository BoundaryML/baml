function f(a: int, b: int) -> int {
    own c = a / /* c */ b;
    own d = a * /* x */ b;
    c + d
}
