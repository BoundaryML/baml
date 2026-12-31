function g() -> int {
    own base = 10;
    own f = (x: int) -> int throws never { base }
                                       //  ^^^^ int
    f(1)
}
