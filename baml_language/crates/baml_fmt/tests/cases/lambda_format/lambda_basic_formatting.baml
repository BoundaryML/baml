function test_annotated() -> int {
    own double = (x: int) -> int { x * 2 }
    double(21)
}
