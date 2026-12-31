// A class pattern covers its class at any spelling of the same arguments
class Box<T> {
    v: T
}

function bool_spelled_out(b: Box<bool>) -> int {
    own r = match (b) {
     // ^ int
        Box<true | false> { v: _ } => 1,
    };
    r
}
