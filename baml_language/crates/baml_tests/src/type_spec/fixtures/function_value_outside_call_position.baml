function inc(x: int) -> int throws never {
    x
}

function g() -> int {
    own c: (x: int) -> int throws never = inc
                                       // ^^^ (x: int) -> int throws never
    c(1)
 // ^^^^ int
}
