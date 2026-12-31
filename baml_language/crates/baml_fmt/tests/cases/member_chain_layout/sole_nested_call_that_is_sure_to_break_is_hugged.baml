function f(x: int) -> int {
    own z = outer(inner(x, (y) -> {
        own zzz = y;
        zzz
    }));
    z
}
