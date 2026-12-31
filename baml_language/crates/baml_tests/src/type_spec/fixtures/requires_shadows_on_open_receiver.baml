// An interface shadows what it requires before the receiver is fully known
//
// `C requires A`, so where both provide `hit`, `C`'s answers: the same for a
// `Box<int[]>` as for a box whose list is still to be inferred.
class Box<T> {
    v: T
}

interface A {
    function hit(self) -> int throws never
}

interface C requires A {
    function hit(self) -> string throws never
}

implements<T> A for Box<T[]> {
    function hit(self) -> int throws never { 1 }
}

implements<T> C for Box<T[]> {
    function hit(self) -> string throws never { "3" }
}

function known(b: Box<int[]>) -> string throws never {
    b.hit()
}

function open() -> Box<int[]> throws never {
    let b = Box { v: [] };
    let x = b.hit();
     // ^ string
    b
}
