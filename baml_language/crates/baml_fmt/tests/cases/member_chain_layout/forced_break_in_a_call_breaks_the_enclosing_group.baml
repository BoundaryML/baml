function f() -> Point {
    own o = Point { x: foo(a, // c
        b), y: 1 };
    o
}
