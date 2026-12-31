function f(x: bool) -> bool {
    own a = !!x;
    own b = !(!x);
    a && b
}
