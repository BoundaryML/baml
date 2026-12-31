function f(x: int) -> int {
    own v = g(x) catch (e) {
        _ => return -1,
    };
    v
}
