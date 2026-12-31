// A condition whose type is an alias is decided as the type itself is
class A { a: int }
type Always = A
type Name = "a" | "b"

function never_ends(x: Always) -> int {
    while (x) {}
}

function negated(x: Name) -> bool {
    own no = !x;
     // ^^ bool
    no
}

type One = "a"
function folded(x: One) -> false {
    own no = !x;
     // ^^ false
    no
}
