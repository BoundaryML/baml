// A destructure headed by an alias tests the type the alias stands for
enum Color { Red Green }
class Dog { name: string }
class Cat { name: string }
class Box<T> { v: T }
type Pup = Dog
type Hound = Pup
type Crate<T> = Box<T>
type Pet = Dog | Cat

function alias_of_an_alias(x: Dog | null) -> string {
    match (x) {
        Hound { name } => name,
//                        ^^^^ string
        null => "",
    }
}

function generic_alias(x: Box<int> | string) -> int {
    match (x) {
        Crate<int> { v } => v,
//                          ^ int
        string => 0,
    }
}

function in_a_list(x: Dog[] | int[]) -> string {
    match (x) {
        [Pup { name }, ..] => name,
//                            ^^^^ string
        _ => "",
    }
}

function in_a_let(x: Dog) -> string {
    let Pup { name } = x;
    name
 // ^^^^ string
}

function other_members_are_left(x: Dog | Cat) -> string {
    let r = match (x) { Pup { name } => name };
     // ^ !error
          //^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^ non-exhaustive
    r
}

// `T {}` on a type without fields is a test for the type.
function no_fields(x: Pet | Color | null) -> int {
    let r = match (x) { Color {} => 1, Pet {} => 2 };
     // ^ !error
          //^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^ non-exhaustive
    r
}
