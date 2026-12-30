// An interface pattern covers each member of a union that is a subtype of
// the interface: a class, another interface, a type parameter, a primitive
interface I { a: bool }
interface J requires I { b: int }
interface K {}
implements K for int {}
class C { a: bool implements I {} }

function interfaces(x: J | int) -> int {
    match (x) {
        I { a } => 1,
//          ^ bool
        let n: int => n,
    }
}

function type_parameters<T extends I>(x: T | null) -> int {
    match (x) {
        null => 0,
        I { a: true } => 1,
        I { a: let no } => 2,
//                 ^^ bool
    }
}

function primitives(x: int | string) -> string {
    match (x) {
        K {} => "k",
        let s: string => s,
//                       ^ string
    }
}

// `a: false` is left.
function still_missing(x: J | C | null) -> int {
    let r = match (x) { null => 0, I { a: true } => 1 };
     // ^ !error
          //^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^ non-exhaustive
    r
}
