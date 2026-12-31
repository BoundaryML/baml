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
        Plain<int> { x } => x,
        let n: int => n,
    }
}

function generic_class(b: Box<int> | int) -> int {
    match (b) {
        Box<int, string> { value } => value,
        let n: int => n,
    }
}

// These two used to crash the compiler.
function plain_interface(n: Named | int) -> string {
    match (n) {
        Named<int> { name } => name,
        let i: int => "int",
    }
}

function generic_interface(h: Holds<int> | int) -> int {
    match (h) {
        Holds<int, string> { held } => held,
        let n: int => n,
    }
}

// No error: the right count.
function valid(b: Box<int> | Plain) -> int {
    match (b) {
        Box<int> { value } => value,
        Plain { x } => x,
    }
}
