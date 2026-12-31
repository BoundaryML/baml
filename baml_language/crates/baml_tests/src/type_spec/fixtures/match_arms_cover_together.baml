// The arms of a match cover its scrutinee together, however each of them
// divides it.

enum Color { Red Green Blue }
enum Solo { Only }
interface Named { name: string }
interface Pet requires Named { age: int }
class Dog { title: string implements Named { name as title } }
class Cat { name: string implements Named {} }
class Opt<T> { v: T? }
class Box<T> { v: T }

type Nums = int[]
type Bits = (bool, Bits?)

function through_an_alias(x: Nums | null) -> int {
    match (x) {
        own n: Nums => 1,
//          ^ user.Nums
        null => 2,
    }
}

function lengths_through_an_alias(x: Nums | null) -> int {
    match (x) {
        [] => 0,
        own [first, ..] => first,
//                         ^^^^^ int
        null => 2,
    }
}

function recursive_tuple(x: Bits) -> bool {
    match (x) {
        own (bit, null) => bit,
//                         ^^^ bool
        own (bit, more: (bool, Bits?)) => bit,
    }
}

function lists_of_a_union(x: Color[] | Solo[]) -> int {
    match (x) {
        own colors: Color[] => 1,
//          ^^^^^^ user.Color[]
        [] => 2,
        [.., Solo.Only] => 3,
    }
}

function elements_of_a_union(x: bool[] | float[]) -> int {
    match (x) {
        [] => 0,
        [true, ..] => 1,
        [false, ..] => 2,
        own floats: float[] => 3,
//          ^^^^^^ float[]
    }
}

function nested_union(x: Opt<int | string>) -> int {
    match (x) {
        own Opt<int | string> { v: i: int } => i,
//                                             ^ int
        Opt<int | string> { v: string } => 1,
        Opt<int | string> { v: null } => 2,
    }
}

function implementors(x: Dog | Cat) -> string {
    match (x) {
        own Named { name } => name,
//                            ^^^^ string
    }
}

function bounded<T extends Named>(x: T) -> string {
    match (x) {
        Named { name: "" } => "nobody",
        own Named { name } => name,
//                            ^^^^ string
    }
}

function required(x: Pet) -> string {
    match (x) {
        own Named { name } => name,
//                            ^^^^ string
    }
}

function field_values(x: Box<bool>) -> int {
    match (x) {
        Box<true | false> { v: true } => 1,
        own Box<bool> { v: no: false } => 2,
//                         ^^ false
    }
}

// Still missing: a list of one `true`.
function a_case_is_left(x: bool[]) -> int {
    own r = match (x) { [] => 0, [false, ..] => 1, [true, _, ..] => 2 };
     // ^ !error
          //^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^ non-exhaustive
    r
}
