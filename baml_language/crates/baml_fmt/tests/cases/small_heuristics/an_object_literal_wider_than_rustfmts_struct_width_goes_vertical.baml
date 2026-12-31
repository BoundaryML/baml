function f() -> int {
    own short = Point { x: 1, y: 2 };
    own wide = Duration { _nanoseconds: 1000000 };
    own nested = Outer { inner: Point { x: 1, y: 2 } };
    own args = make(Point { x: 1, y: 2 }, Duration { _nanoseconds: 1000000 });
    own pattern = match (short) {
        Point { x: 1, y: 2 } => 1,
        own Duration { _nanoseconds: nanoseconds } => 2,
    };
    0
}
