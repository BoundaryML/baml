// A destructure head takes as many type arguments as its declaration. Each
// function below makes one mistake and gets one error.

class Plain {
    x: int
}

class Box<T> {
    value: T
}

interface Named {
    name: string
}

interface Holds<T> {
    held: T
}

function plain_class(p: Plain | int) -> int {
    match (p) {
        own Plain<int> { x } => x,
        own n: int => n,
    }
}

function generic_class(b: Box<int> | int) -> int {
    match (b) {
        own Box<int, string> { value } => value,
        own n: int => n,
    }
}

// These two used to crash the compiler.
function plain_interface(n: Named | int) -> string {
    match (n) {
        own Named<int> { name } => name,
        own i: int => "int",
    }
}

function generic_interface(h: Holds<int> | int) -> int {
    match (h) {
        own Holds<int, string> { held } => held,
        own n: int => n,
    }
}

// No error: the right count.
function valid(b: Box<int> | Plain) -> int {
    match (b) {
        own Box<int> { value } => value,
        own Plain { x } => x,
    }
}
