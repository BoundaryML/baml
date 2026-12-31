// A bound is met through a `requires` chain of any length
interface Root {
    function r(self) -> int throws never
}

interface R1 requires Root {}
interface R2 requires R1 {}
interface R3 requires R2 {}
interface R4 requires R3 {}
interface R5 requires R4 {}
interface R6 requires R5 {}
interface R7 requires R6 {}
interface R8 requires R7 {}
interface R9 requires R8 {}

function need<T extends Root>(x: T) -> int throws never {
    x.r()
}

function need_all<T extends Root>(xs: T[]) -> int throws never {
    0
}

function bounded<T extends R9>(c: T) -> int throws never {
    let n = need_all([c]) + need(c);
     // ^ int
    n
}
