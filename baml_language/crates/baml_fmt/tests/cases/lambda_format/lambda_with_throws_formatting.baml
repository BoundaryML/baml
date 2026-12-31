function test_throws() -> int {
    own risky = (x: int) -> int throws string { x }
    risky(42)
}
