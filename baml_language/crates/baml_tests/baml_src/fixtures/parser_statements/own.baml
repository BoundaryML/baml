function own_statements() -> int {
    // Inferred type
    own x = 1;

    // Written type
    own y: int = 2;

    // An array
    own z: int[] = [1, 2, 3];

    // An object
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