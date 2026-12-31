// A type without values needs no arm, whatever its spelling
type Nothing = never
type Loop = (bool, Loop | null)
class Impossible { n: Nothing }
class Box<T> { v: T }

function through_an_alias(x: Impossible | bool) -> bool {
    match (x) {
        own b: bool => b,
//                     ^ bool
    }
}

function nested(x: Box<Box<Nothing>> | int) -> int {
    match (x) {
        own i: int => i,
//                    ^ int
    }
}

function recursive(x: Loop | null) -> int {
    own r = match (x) { null => 0 };
     // ^ !error
          //^^^^^^^^^^^^^^^^^^^^^^^ non-exhaustive
    r
}
