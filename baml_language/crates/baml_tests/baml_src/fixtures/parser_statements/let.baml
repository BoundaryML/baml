function let_statements() -> int {
    // Inferred type let
    own x = 1;

    // Typed let
    own y: int = 2;

    // Array typed let
    own z: int[] = [1, 2, 3];

    // Object typed let
    own point: Point = Point {
        x: 1,
        y: 2,
    };

    return point.x + point.y;
}

class Point {
    x: int
    y: int
}